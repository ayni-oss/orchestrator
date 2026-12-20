use super::{Cli, Error, Result, Value, json, v1};
use std::io::{self, IsTerminal as _, Write as _};
use v1::project_service_client::ProjectServiceClient;

async fn inventory(c: &Cli) -> Result<Vec<(v1::Workspace, v1::Project)>> {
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
        for ws in page.workspaces {
            if c.args.get("workspace").is_some_and(|id| id != ws.id) {
                continue;
            }
            let mut cursor = String::new();
            loop {
                let projects = client
                    .list_projects(v1::ListProjectsRequest {
                        workspace_id: ws.id.clone(),
                        after_id: cursor,
                        limit: 32,
                    })
                    .await?
                    .into_inner();
                rows.extend(projects.projects.into_iter().map(|p| (ws.clone(), p)));
                cursor = projects.next_after_id;
                if cursor.is_empty() {
                    break;
                }
            }
        }
        after = page.next_after_id;
        if after.is_empty() {
            break;
        }
    }
    Ok(rows)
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
    use super::*;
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
