use super::{Cli, Error, Result, Value, json, v1};
use std::io::{self, IsTerminal as _, Write as _};
use v1::project_service_client::ProjectServiceClient;

#[path = "project_model.rs"]
mod model;

const WORKSPACE: &str = "CreateWorkspace";
const PROJECT: &str = "CreateProject";

async fn workspaces(c: &Cli) -> Result<Vec<v1::Workspace>> {
    let mut client = ProjectServiceClient::new(c.channel.clone());
    let mut after = String::new();
    let mut rows = Vec::new();
    loop {
        let page = client
            .list_workspaces(v1::ListWorkspacesRequest {
                after_id: after,
                limit: 32,
            })
            .await?
            .into_inner();
        rows.extend(page.workspaces);
        after = page.next_after_id;
        if after.is_empty() {
            return Ok(rows);
        }
    }
}

async fn projects(c: &Cli, workspace: &str) -> Result<Vec<v1::Project>> {
    let mut client = ProjectServiceClient::new(c.channel.clone());
    let mut after = String::new();
    let mut rows = Vec::new();
    loop {
        let page = client
            .list_projects(v1::ListProjectsRequest {
                workspace_id: workspace.into(),
                after_id: after,
                limit: 32,
            })
            .await?
            .into_inner();
        if page
            .projects
            .iter()
            .any(|p| p.workspace_id != workspace || p.id.is_empty())
        {
            return Err(Error::invalid(
                "Project list does not match the selected workspace.",
            ));
        }
        rows.extend(page.projects);
        after = page.next_after_id;
        if after.is_empty() {
            return Ok(rows);
        }
    }
}

async fn inventory(c: &Cli) -> Result<Vec<(v1::Workspace, v1::Project)>> {
    let mut rows = Vec::new();
    for ws in workspaces(c).await? {
        if c.args.get("workspace").is_some_and(|id| id != ws.id) {
            continue;
        }
        rows.extend(
            projects(c, &ws.id)
                .await?
                .into_iter()
                .map(|p| (ws.clone(), p)),
        );
    }
    Ok(rows)
}

fn workspace_id<'a>(
    rows: &'a [v1::Workspace],
    name: &str,
    id: Option<&str>,
) -> Result<Option<&'a str>> {
    if let Some(id) = id {
        let workspace = rows
            .iter()
            .find(|w| w.id == id)
            .ok_or_else(|| Error::blocked("The requested workspace ID is unavailable."))?;
        return Ok(Some(&workspace.id));
    }
    let ids = rows
        .iter()
        .filter(|w| w.display_name.eq_ignore_ascii_case(name))
        .map(|w| w.id.as_str())
        .collect::<Vec<_>>();
    match ids.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(*id)),
        _ => Err(Error::usage(format!(
            "Several workspaces match. Choose --workspace with one of these IDs: {}",
            ids.join(", ")
        ))),
    }
}

fn existing_project(rows: Vec<v1::Project>, name: &str) -> Result<Option<v1::Project>> {
    let mut matches = rows
        .into_iter()
        .filter(|p| p.display_name.eq_ignore_ascii_case(name));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::usage(
            "Several projects match. Use project list and project use ID to select one.",
        ));
    }
    Ok(first)
}

enum Setup {
    Workspace(v1::CreateWorkspaceRequest),
    Project(v1::CreateProjectRequest),
    Existing(String),
}

async fn setup(c: &Cli, name: &str) -> Result<Setup> {
    // A lost reply can leave the new resource visible. Replaying the original
    // request before discovery recovers its receipt even if it has been renamed.
    if let Some(req) = c.pending(PROJECT)? {
        return Ok(Setup::Project(req));
    }
    if let Some(req) = c.pending(WORKSPACE)? {
        return Ok(Setup::Workspace(req));
    }
    let rows = workspaces(c).await?;
    if let Some(id) = workspace_id(&rows, name, c.args.get("workspace"))? {
        return Ok(Setup::Existing(id.into()));
    }
    Ok(Setup::Workspace(v1::CreateWorkspaceRequest {
        idempotency_key: Cli::key(),
        display_name: name.into(),
    }))
}

async fn create_workspace(c: &mut Cli, req: v1::CreateWorkspaceRequest) -> Result<String> {
    c.begin(WORKSPACE, &req)?;
    let result = ProjectServiceClient::new(c.channel.clone())
        .create_workspace(req)
        .await?
        .into_inner();
    let id = result
        .workspace
        .map(|w| w.id)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::invalid("Missing created workspace."))?;
    if !result.receipt.is_some_and(|r| {
        r.kind() == v1::CommandReceiptKind::CreateWorkspace
            && !r.command_id.is_empty()
            && r.workspace_id == id
    }) {
        return Err(Error::invalid(
            "Workspace receipt does not match the created workspace.",
        ));
    }
    c.finish(WORKSPACE)?;
    Ok(id)
}

async fn create_project(c: &mut Cli, req: v1::CreateProjectRequest) -> Result<Value> {
    c.begin(PROJECT, &req)?;
    let workspace = req.workspace_id.clone();
    let result = ProjectServiceClient::new(c.channel.clone())
        .create_project(req)
        .await?
        .into_inner();
    complete_project(c, &workspace, result)
}

fn complete_project(
    c: &mut Cli,
    workspace: &str,
    result: v1::CreateProjectResponse,
) -> Result<Value> {
    let project = result
        .project
        .filter(|p| !p.id.is_empty() && p.workspace_id == workspace)
        .ok_or_else(|| Error::invalid("Missing project in the requested workspace."))?;
    let receipt = result
        .receipt
        .filter(|r| {
            r.kind() == v1::CommandReceiptKind::CreateProject
                && !r.command_id.is_empty()
                && (r.workspace_id.as_str(), &r.project_id) == (workspace, &project.id)
        })
        .ok_or_else(|| Error::invalid("Project receipt does not match the created project."))?;
    select(c, &project, Some(receipt.command_id))
}

fn select(c: &mut Cli, project: &v1::Project, command: Option<String>) -> Result<Value> {
    c.state.select_project(&project.workspace_id, &project.id);
    let created = command.is_some();
    if let Some(id) = command {
        c.state.receipts.insert("project".into(), id);
        c.finish(PROJECT)?;
    } else {
        c.save()?;
    }
    Ok(
        json!({"workspaceId":project.workspace_id,"projectId":project.id,
        "project":project.display_name,"goal":project.goal,"created":created,
        "selection":c.state.summary()}),
    )
}

async fn create(c: &mut Cli) -> Result<Value> {
    let name = c
        .args
        .pos
        .first()
        .cloned()
        .ok_or_else(|| Error::usage("Provide project create NAME."))?;
    ayni_orchestrator_api::validation::display_name(&name, "display_name")
        .map_err(|_| Error::usage("Use a nonblank project name up to 256 bytes without surrounding whitespace or controls."))?;
    if c.args.get("goal").is_some_and(|s| {
        s.len() > 16_384
            || s.chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\n'))
    }) {
        return Err(Error::usage(
            "Use a project goal up to 16384 bytes without control characters other than tabs and newlines.",
        ));
    }
    let workspace = match setup(c, &name).await? {
        Setup::Workspace(req) => create_workspace(c, req).await?,
        Setup::Project(req) => return create_project(c, req).await,
        Setup::Existing(id) => id,
    };
    if let Some(project) = existing_project(projects(c, &workspace).await?, &name)? {
        return select(c, &project, None);
    }
    let req = v1::CreateProjectRequest {
        idempotency_key: Cli::key(),
        display_name: name,
        workspace_id: workspace,
        goal: c.args.get("goal").unwrap_or_default().into(),
    };
    create_project(c, req).await
}

fn choose(
    rows: &[(v1::Workspace, v1::Project)],
    query: Option<&str>,
    interactive: bool,
) -> Result<usize> {
    let matches: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| {
            query.is_none_or(|q| q == p.id || p.display_name.eq_ignore_ascii_case(q))
        })
        .collect();
    if let [(i, _)] = matches.as_slice() {
        return Ok(*i);
    }
    if matches.is_empty() {
        return Err(Error::blocked(
            "No matching project. Check project list and workspace access.",
        ));
    }
    if !interactive {
        return Err(Error::usage(
            "Select a unique project ID from project list.",
        ));
    }
    for (number, (_, (w, p))) in matches.iter().enumerate() {
        eprintln!(
            "{:>3}   {:?} / {:?}   {}",
            number + 1,
            w.display_name,
            p.display_name,
            p.id
        );
    }
    eprint!("Choose a project number > ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    line.trim()
        .parse::<usize>()
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| matches.get(i))
        .map(|(i, _)| *i)
        .ok_or_else(|| Error::usage("Select one of the listed numbers."))
}

pub(super) async fn execute(c: &mut Cli) -> Result<Value> {
    if c.args.cmd == "project model" {
        return model::execute(c).await;
    }
    if c.args.cmd == "project create" {
        return create(c).await;
    }
    let rows = inventory(c).await?;
    if c.args.cmd == "project list" {
        return Ok(json!({"projects":rows.iter().map(|(w,p)|json!({
            "workspace":w.display_name,"workspaceId":w.id,"project":p.display_name,"projectId":p.id,
            "selected":p.id==c.state.project && w.id==c.state.workspace
        })).collect::<Vec<_>>()}));
    }
    let i = choose(
        &rows,
        c.args
            .pos
            .first()
            .map(String::as_str)
            .or_else(|| c.args.get("project")),
        !c.args.flag("json") && io::stdin().is_terminal() && io::stderr().is_terminal(),
    )?;
    let (w, p) = &rows[i];
    c.state.select_project(&w.id, &p.id);
    c.save()?;
    Ok(json!({"workspace":w.display_name,"project":p.display_name,"selection":c.state.summary()}))
}

#[cfg(test)]
mod tests {
    use super::super::{Args, State};
    use super::*;

    fn workspace(id: &str, name: &str) -> v1::Workspace {
        v1::Workspace {
            id: id.into(),
            display_name: name.into(),
            ..Default::default()
        }
    }

    fn project(id: &str) -> v1::Project {
        v1::Project {
            id: id.into(),
            workspace_id: "w".into(),
            display_name: "Example".into(),
            goal: "Keep me".into(),
            ..Default::default()
        }
    }

    #[test]
    fn setup_uses_only_a_unique_workspace_and_never_falls_back_from_an_id() -> Result<()> {
        let single = [workspace("w", "Example")];
        assert_eq!(workspace_id(&[], "Example", None)?, None);
        assert_eq!(workspace_id(&single, "example", None)?, Some("w"));
        assert_eq!(workspace_id(&single, "Other", Some("w"))?, Some("w"));
        assert!(workspace_id(&single, "Example", Some("missing")).is_err());
        let duplicates = [workspace("w", "Example"), workspace("x", "example")];
        assert!(workspace_id(&duplicates, "Example", None).is_err());
        assert_eq!(workspace_id(&duplicates, "Example", Some("x"))?, Some("x"));
        assert!(existing_project(vec![project("p"), project("q")], "example").is_err());
        assert!(existing_project(vec![project("p")], "new")?.is_none());
        Ok(())
    }

    fn session(path: &std::path::Path, args: &[&str]) -> Result<Cli> {
        let mut args = Args::parse(args.iter().map(|s| (*s).into()))?;
        let mut state = State::load(path)?;
        state.prepare(&mut args)?;
        Ok(Cli {
            args,
            state,
            path: path.into(),
            // No listener is required. Recovery must bypass live discovery.
            channel: tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
        })
    }

    #[tokio::test]
    async fn resume_replays_both_original_requests_before_discovery_and_saves_selection()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let mut c = session(
            &path,
            &["project", "create", "Example", "--goal", "Original"],
        )?;
        let ws = v1::CreateWorkspaceRequest {
            idempotency_key: Cli::key(),
            display_name: "Example".into(),
        };
        c.begin(WORKSPACE, &ws)?;
        let mut c = session(&path, &["resume"])?;
        let Setup::Workspace(retry) = setup(&c, "Example").await? else {
            return Err(Error::invalid("Expected a workspace retry."));
        };
        assert_eq!(retry, ws);
        c.begin(WORKSPACE, &retry)?;
        c.finish(WORKSPACE)?;
        let request = v1::CreateProjectRequest {
            idempotency_key: Cli::key(),
            workspace_id: "w".into(),
            display_name: "Example".into(),
            goal: "Original".into(),
        };
        c.begin(PROJECT, &request)?;
        let mut c = session(&path, &["resume", "--json"])?;
        let Setup::Project(retry) = setup(&c, "Example").await? else {
            return Err(Error::invalid("Expected a project retry."));
        };
        assert_eq!(retry, request);
        c.begin(PROJECT, &retry)?;
        let response = v1::CreateProjectResponse {
            project: Some(project("p")),
            receipt: Some(v1::CommandReceipt {
                command_id: "receipt".into(),
                kind: v1::CommandReceiptKind::CreateProject.into(),
                workspace_id: "w".into(),
                project_id: "p".into(),
                ..Default::default()
            }),
        };
        assert!(complete_project(&mut c, "wrong", response.clone()).is_err());
        assert!(
            complete_project(
                &mut c,
                "w",
                v1::CreateProjectResponse {
                    project: response.project.clone(),
                    receipt: None,
                }
            )
            .is_err()
        );
        assert_eq!(
            c.pending::<v1::CreateProjectRequest>(PROJECT)?,
            Some(request)
        );
        let created = complete_project(&mut c, "w", response)?;
        assert_eq!(created["created"], true);
        let saved = State::load(&path)?;
        assert_eq!(saved.project, "p");
        assert_eq!(saved.workspace, "w");
        assert!(saved.summary()["pending"].is_null());
        Ok(())
    }

    #[tokio::test]
    async fn reuse_preserves_the_existing_goal_and_clears_an_unrelated_selection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let mut c = session(
            &path,
            &["project", "create", "Example", "--goal", "Different"],
        )?;
        c.state.select_project("other", "previous");
        c.state.attempt = "old".into();
        let p = existing_project(vec![project("p")], "example")?
            .ok_or_else(|| Error::invalid("Missing selected project."))?;
        let selected = select(&mut c, &p, None)?;
        assert_eq!(selected["created"], false);
        assert_eq!(selected["goal"], "Keep me");
        let saved = State::load(&path)?;
        assert!(saved.attempt.is_empty());
        assert_eq!(saved.project, "p");
        Ok(())
    }

    #[test]
    fn ambiguous_names_require_selection() -> Result<()> {
        let rows = ["a", "b"].map(|id| {
            (
                v1::Workspace::default(),
                v1::Project {
                    id: id.into(),
                    display_name: "Example".into(),
                    ..Default::default()
                },
            )
        });
        assert!(choose(&rows, Some("example"), false).is_err());
        assert_eq!(choose(&rows, Some("b"), false)?, 1);
        Ok(())
    }
}
