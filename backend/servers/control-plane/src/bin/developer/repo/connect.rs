//! Add an existing, authorized App repository to the local catalog only.
use super::{Catalog, Cli, Connections, Error, Result, Value, catalog, summary, v1};

const METHOD: &str = "ConnectRepository";

fn owner(name: &str) -> Result<&str> {
    name.split_once('/')
        .filter(|(owner, repo)| {
            !owner.is_empty()
                && !repo.is_empty()
                && !repo
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("git"))
                && owner
                    .bytes()
                    .chain(repo.bytes())
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .map(|(owner, _)| owner)
        .ok_or_else(|| {
            Error::usage("Use a full GitHub repository name such as organization/repository.")
        })
}

async fn connection(c: &Cli) -> Result<v1::Connection> {
    let mut service = Connections::new(c.channel.clone());
    let mut after_id = String::new();
    let mut matches = Vec::new();
    loop {
        let page = service
            .list_connections(v1::ListConnectionsRequest {
                after_id: after_id.clone(),
                limit: 100,
            })
            .await?
            .into_inner();
        matches.extend(page.connections.into_iter().filter(|v| {
            v.provider == "github"
                && v.capability == "source_control"
                && v.enabled
                && v.status == "ready"
                && c.args.get("connection").is_none_or(|id| id == v.id)
        }));
        if page.next_after_id.is_empty() {
            break;
        }
        if after_id == page.next_after_id {
            return Err(Error::invalid("Connection cursor did not advance."));
        }
        after_id = page.next_after_id;
    }
    match matches.len() {
        0 => Err(Error::blocked(
            "Validate the installed GitHub source connection first.",
        )),
        1 => Ok(matches.remove(0)),
        _ => Err(Error::usage("Select one GitHub App with --connection ID.")),
    }
}

fn next(page: u32, next: u32, reason: &str) -> Result<u32> {
    if !reason.is_empty() {
        return Err(Error::blocked(format!(
            "GitHub App discovery failed ({reason})."
        )));
    }
    if next != 0 && (next <= page || next > 1000) {
        return Err(Error::invalid("GitHub discovery cursor did not advance."));
    }
    Ok(next)
}

async fn installation(c: &Cli, app: &v1::Connection, owner: &str) -> Result<u64> {
    let mut service = Catalog::new(c.channel.clone());
    let mut page = 1;
    while page > 0 {
        let found = service
            .list_github_installations(v1::ListGithubInstallationsRequest {
                connection_id: app.id.clone(),
                expected_connection_revision: app.revision,
                page,
            })
            .await?
            .into_inner();
        page = next(page, found.next_page, &found.safe_reason)?;
        if let Some(i) = found
            .installations
            .into_iter()
            .find(|i| i.account_login.eq_ignore_ascii_case(owner) && !i.suspended)
        {
            return Ok(i.installation_id);
        }
    }
    Err(Error::blocked(
        "No authorized installation for this repository owner.",
    ))
}

async fn discover(c: &Cli, name: &str) -> Result<v1::ConnectRepositoryRequest> {
    let app = connection(c).await?;
    let installation_id = installation(c, &app, owner(name)?).await?;
    let mut service = Catalog::new(c.channel.clone());
    let mut page = 1;
    while page > 0 {
        let result = service
            .list_github_repositories(v1::ListGithubRepositoriesRequest {
                connection_id: app.id.clone(),
                expected_connection_revision: app.revision,
                installation_id,
                page,
            })
            .await?
            .into_inner();
        page = next(page, result.next_page, &result.safe_reason)?;
        if let Some(r) = result
            .repositories
            .into_iter()
            .find(|r| r.full_name.eq_ignore_ascii_case(name))
        {
            return Ok(v1::ConnectRepositoryRequest {
                connection_id: app.id,
                expected_connection_revision: app.revision,
                installation_id,
                provider_repository_id: r.provider_repository_id,
                idempotency_key: Cli::key(),
            });
        }
    }
    Err(Error::blocked(
        "Repository unavailable to this GitHub App installation. Review the installation scope.",
    ))
}

pub(super) async fn execute(c: &mut Cli, name: &str) -> Result<Value> {
    owner(name)?;
    let req = if let Some(saved) = c.pending(METHOD)? {
        saved
    } else {
        if let Some(repo) = catalog(c).await?.into_iter().find(|r| {
            r.full_name.eq_ignore_ascii_case(name)
                && c.args
                    .get("connection")
                    .is_none_or(|id| r.connection_id == id)
        }) {
            c.state.repository.clone_from(&repo.id);
            c.save()?;
            return Ok(summary(&repo));
        }
        discover(c, name).await?
    };
    c.begin(METHOD, &req)?;
    let op = Catalog::new(c.channel.clone())
        .connect_repository(req.clone())
        .await?
        .into_inner()
        .operation
        .ok_or_else(|| Error::invalid("Missing catalog receipt."))?;
    if (
        &op.idempotency_key,
        &op.connection_id,
        op.connection_revision,
        op.installation_id,
        op.provider_repository_id,
    ) != (
        &req.idempotency_key,
        &req.connection_id,
        req.expected_connection_revision,
        req.installation_id,
        req.provider_repository_id,
    ) {
        return Err(Error::conflict(
            "Catalog receipt does not match the selected repository.",
        ));
    }
    if op.state == "accepted" {
        return Err(Error::blocked(
            "Catalog discovery is pending. Use resume to reconcile it.",
        ));
    }
    c.state.receipts.insert("catalog".into(), op.id);
    let Some(repo) = op
        .repository
        .filter(|r| op.state == "completed" && r.full_name.eq_ignore_ascii_case(name))
    else {
        c.finish(METHOD)?;
        return Err(Error::blocked(format!(
            "Repository connection did not complete ({}). Check the App installation.",
            op.safe_reason
        )));
    };
    c.state.repository.clone_from(&repo.id);
    c.finish(METHOD)?;
    Ok(summary(&repo))
}

#[cfg(test)]
mod tests {
    #[test]
    fn exact_names_and_monotonic_cursors_only() {
        assert_eq!(super::owner("example/test").ok(), Some("example"));
        for name in [
            "repo",
            "/repo",
            "example/name/extra",
            "example/test.git",
            "https://example/repo",
        ] {
            assert!(super::owner(name).is_err());
        }
        assert!(super::next(2, 2, "").is_err());
        assert!(super::next(2, 0, "access_denied").is_err());
    }
}
