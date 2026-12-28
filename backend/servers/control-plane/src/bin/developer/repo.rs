//! Catalog and project access. Inspecting a branch never grants execution access.
use super::{Cli, Error, Result, v1};
use serde_json::{Value, json};
use v1::{
    connection_service_client::ConnectionServiceClient as Connections,
    repository_service_client::RepositoryServiceClient as Catalog,
    runtime_preparation_service_client::RuntimePreparationServiceClient as Runtimes,
};

#[path = "repo/builder.rs"]
mod builder;
#[path = "repo/connect.rs"]
mod connect;
#[path = "repo/inspect.rs"]
mod inspect;
#[path = "repo/prepare.rs"]
mod prepare;
#[path = "repo/setup.rs"]
mod setup;
#[path = "repo/upgrade.rs"]
mod upgrade;

pub(super) async fn execute(c: &mut Cli) -> Result<Value> {
    let selector = c
        .args
        .pos
        .first()
        .cloned()
        .unwrap_or_else(|| c.args.get("repo").unwrap_or_default().to_owned());
    match c.args.cmd.as_str() {
        "repo connect" => connect::execute(c, &selector).await,
        "repo status" => status(c, &selector).await,
        "repo allow" => allow(c, &selector).await,
        "repo attach" => attach(c, &selector).await,
        "repo inspect" => inspect::execute(c, &selector).await,
        "repo upgrade" => upgrade::execute(c, &selector).await,
        "repo review-builder" => builder::execute(c, &selector).await,
        "repo prepare" => prepare::execute(c, &selector).await,
        _ => Err(Error::usage(
            "Choose repo connect, status, allow, attach, inspect, upgrade, review-builder or prepare.",
        )),
    }
}

async fn catalog(c: &Cli) -> Result<Vec<v1::Repository>> {
    let mut client = Catalog::new(c.channel.clone());
    let mut repositories = Vec::new();
    let mut after_id = String::new();
    loop {
        let page = client
            .list_repositories(v1::ListRepositoriesRequest {
                after_id: after_id.clone(),
                limit: 100,
            })
            .await?
            .into_inner();
        repositories.extend(page.repositories);
        if page.next_after_id.is_empty() {
            return Ok(repositories);
        }
        if page.next_after_id == after_id {
            return Err(Error::invalid("Repository catalog cursor did not advance."));
        }
        after_id = page.next_after_id;
    }
}

fn lookup(mut repos: Vec<v1::Repository>, selector: &str) -> Result<v1::Repository> {
    if let Some(index) = repos.iter().position(|repo| repo.id == selector) {
        return Ok(repos.swap_remove(index));
    }
    let mut matches = repos.into_iter().filter(|repo| {
        repo.full_name.eq_ignore_ascii_case(selector)
            || repo
                .full_name
                .split_once('/')
                .is_some_and(|(_, name)| name.eq_ignore_ascii_case(selector))
    });
    let selected = matches.next().ok_or_else(|| {
        Error::blocked(
            "Repository missing from the catalog. Connect it in the local repository settings.",
        )
    })?;
    if matches.next().is_some() {
        return Err(Error::usage("Ambiguous repository. Choose its catalog ID."));
    }
    Ok(selected)
}

pub(super) async fn resolve(c: &Cli, selector: &str) -> Result<v1::Repository> {
    let selection = if selector.is_empty() {
        &c.state.repository
    } else {
        selector
    };
    if selection.is_empty() {
        return Err(Error::usage("Select a repository by ID or owner/name."));
    }
    lookup(catalog(c).await?, selection)
}

pub(super) async fn readiness(
    c: &Cli,
    repo_id: &str,
) -> Result<v1::GetRepositoryReadinessResponse> {
    if c.state.workspace.is_empty() || c.state.project.is_empty() {
        return Err(Error::usage(
            "Select a workspace and project to check repository access.",
        ));
    }
    Ok(Catalog::new(c.channel.clone())
        .get_repository_readiness(v1::GetRepositoryReadinessRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            repository_id: repo_id.into(),
        })
        .await?
        .into_inner())
}

fn summary(repo: &v1::Repository) -> Value {
    json!({"repository":repo.full_name,"repository_id":repo.id,"default_branch":repo.default_branch})
}

async fn status(c: &Cli, selector: &str) -> Result<Value> {
    if selector.is_empty() && c.state.repository.is_empty() {
        let repos = catalog(c).await?;
        return Ok(json!({"repositories":repos.iter().map(summary).collect::<Vec<_>>()}));
    }
    let repo = resolve(c, selector).await?;
    let mut result = summary(&repo);
    if !c.state.workspace.is_empty() && !c.state.project.is_empty() {
        let info = readiness(c, &repo.id).await?;
        result["readiness"] = json!({
            "workspace_available":info.workspace_available,
            "project_associated":info.project_associated,
            "research":info.research().as_str_name(),
            "runtime":info.runtime().as_str_name(),
            "execution":info.execution().as_str_name(),
            "publication":info.publication().as_str_name(),
            "selected_preparation_id": info.preparation_id
        });
    } else {
        result["readiness"] =
            json!("Select a workspace and project for execution and publication readiness.");
    }
    if let Some(inspection) = inspect::latest(c, &repo.id).await? {
        result["last_inspection"] = inspect::report(c, &inspection).await?;
    }
    result["runtime"] = prepare::status(c, &repo.id).await?;
    Ok(result)
}

async fn allow(c: &mut Cli, selector: &str) -> Result<Value> {
    let request = if let Some(saved) = c.pending("SetWorkspaceRepository")? {
        saved
    } else {
        if c.state.workspace.is_empty() {
            return Err(Error::usage(
                "Select a workspace before allowing a repository.",
            ));
        }
        let repo = resolve(c, selector).await?;
        let preview = json!({"workspace_id":c.state.workspace,"repository":repo.full_name,
            "repository_id":repo.id,"access":"Make this repository available to all projects in the workspace."});
        if !c.approve("repo allow", &preview)? {
            return c.preview("repo allow", &preview);
        }
        v1::SetWorkspaceRepositoryRequest {
            idempotency_key: Cli::key(),
            workspace_id: c.state.workspace.clone(),
            repository_id: repo.id,
            available: true,
        }
    };
    if !request.available {
        return Err(Error::invalid("Repository grant must enable availability."));
    }
    c.begin("SetWorkspaceRepository", &request)?;
    let receipt = Catalog::new(c.channel.clone())
        .set_workspace_repository(request.clone())
        .await?
        .into_inner();
    c.state.repository.clone_from(&request.repository_id);
    c.finish("SetWorkspaceRepository")?;
    Ok(
        json!({"workspace_id":request.workspace_id,"repository_id":request.repository_id,"command_id":receipt.command_id}),
    )
}

async fn attach(c: &mut Cli, selector: &str) -> Result<Value> {
    let request = if let Some(saved) = c.pending("AssociateProjectRepository")? {
        saved
    } else {
        let repo = resolve(c, selector).await?;
        if !readiness(c, &repo.id).await?.workspace_available {
            return Err(Error::blocked(
                "Make the repository available with repo allow before attaching it.",
            ));
        }
        let preview = json!({"workspace_id":c.state.workspace,"project_id":c.state.project,
            "repository":repo.full_name,"repository_id":repo.id,"access":"Associate this repository with this project for reviewed runs."});
        if !c.approve("repo attach", &preview)? {
            return c.preview("repo attach", &preview);
        }
        v1::AssociateProjectRepositoryRequest {
            idempotency_key: Cli::key(),
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            repository_id: repo.id,
        }
    };
    c.begin("AssociateProjectRepository", &request)?;
    let receipt = Catalog::new(c.channel.clone())
        .associate_project_repository(request.clone())
        .await?
        .into_inner();
    c.state.repository.clone_from(&request.repository_id);
    c.finish("AssociateProjectRepository")?;
    Ok(
        json!({"workspace_id":request.workspace_id,"project_id":request.project_id,
        "repository_id":request.repository_id,"command_id":receipt.command_id}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_names_require_exact_catalog_identity() -> Result<()> {
        let make = |id: &str, name: &str| v1::Repository {
            id: id.into(),
            full_name: name.into(),
            ..Default::default()
        };
        let repos = vec![make("one", "Team/Tool"), make("two", "Another/tool")];
        assert!(lookup(repos.clone(), "tool").is_err());
        assert_eq!(lookup(repos.clone(), "team/tool")?.id, "one");
        assert_eq!(lookup(repos, "two")?.full_name, "Another/tool");
        assert!(lookup(vec![make("one", "a/b"), make("two", "A/B")], "a/b").is_err());
        Ok(())
    }
}
