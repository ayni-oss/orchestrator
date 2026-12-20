//! Only App-authenticated publication enters this path. Signing and visible
//! writes have separate, durable one-use permits. Rechecks are read-only.
#[path = "objects.rs"]
mod objects;
#[cfg(test)]
#[path = "signed_tests.rs"]
mod tests;
use super::{
    Client, Configuration, Prepared, PublicationRun, PublicationWorkerRequest as Request, Result,
    expired, failure, git, github, identity_conflict, recover, report, worker,
};

async fn block(http: &Client, c: &Configuration, run: &PublicationRun, reason: &str) -> Result {
    report(http, c, run, failure(run, "blocked", reason)).await
}

fn expected(run: &PublicationRun) -> Option<&str> {
    run.command
        .revision_target
        .as_ref()
        .map(|_| run.command.source_commit.as_str())
}

async fn ready(
    http: &Client,
    c: &Configuration,
    run: &PublicationRun,
    prepared: &Prepared,
) -> Result<bool> {
    let command = &run.command;
    if git::head(prepared, c, &command.branch).await?.as_deref() != expected(run) {
        block(http, c, run, "publication_ref_conflict").await?;
        return Ok(false);
    }
    if let Some(head) = expected(run) {
        match github::reconcile(http, c, command, head).await {
            Ok(Some(_)) => (),
            Err(error) if !identity_conflict(&error.to_string()) => return Err(error),
            _ => {
                block(http, c, run, "publication_identity_conflict").await?;
                return Ok(false);
            }
        }
    }
    if expired(run) {
        block(http, c, run, "publication_expired").await?;
        return Ok(false);
    }
    Ok(true)
}

async fn signed_object(
    http: &Client,
    c: &Configuration,
    run: &PublicationRun,
    prepared: &Prepared,
) -> Result<Option<String>> {
    if run.state == "prepared" && !run.commit_sha.is_empty() && run.tree_sha == prepared.tree {
        return Ok(Some(run.commit_sha.clone()));
    }
    if run.state != "claimed" || !run.tree_sha.is_empty() || !run.commit_sha.is_empty() {
        block(http, c, run, "publication_signing_uncertain").await?;
        return Ok(None);
    }
    if !ready(http, c, run, prepared).await? {
        return Ok(None);
    }
    let permit = worker(
        http,
        c,
        run,
        &Request::BeginSigning {
            tree_sha: prepared.tree.clone(),
        },
    )
    .await?;
    if !permit.authorized {
        return Err("publication signing fenced".into());
    }
    if let Ok(sha) = objects::create(http, c, prepared, &run.command).await {
        Ok(Some(sha))
    } else {
        block(http, c, run, "publication_signing_uncertain").await?;
        Ok(None)
    }
}

pub(super) async fn deliver(
    http: &Client,
    c: &Configuration,
    run: &PublicationRun,
    mut prepared: Prepared,
) -> Result {
    let Some(sha) = signed_object(http, c, run, &prepared).await? else {
        return Ok(());
    };
    if objects::verify(http, c, &prepared, &run.command, &sha)
        .await
        .is_err()
    {
        return block(http, c, run, "publication_signature_invalid").await;
    }
    let app = c.app.as_ref().ok_or("publication binding missing")?;
    let result = worker(
        http,
        c,
        run,
        &Request::Verified {
            tree_sha: prepared.tree.clone(),
            commit_sha: sha.clone(),
            bot_login: app.bot_login.clone(),
            bot_user_id: app.bot_user_id.clone(),
        },
    )
    .await?;
    let retained = result.run.ok_or("verified identity missing")?;
    if !result.authorized
        || retained.state != "prepared"
        || retained.command != run.command
        || retained.commit_sha != sha
        || retained.tree_sha != prepared.tree
    {
        return Err("verified identity conflict".into());
    }
    prepared.commit = sha;
    if !ready(http, c, &retained, &prepared).await? {
        return Ok(());
    }
    // Consume permission before the first ref write. A timeout can only lead
    // to read-only reconciliation, even when GitHub now has the expected ref.
    let permit = worker(http, c, &retained, &Request::BeginCreate).await?;
    if !permit.authorized {
        return Err("publication create fenced".into());
    }
    publish(http, c, &retained, &prepared).await
}

async fn publish(
    http: &Client,
    c: &Configuration,
    run: &PublicationRun,
    prepared: &Prepared,
) -> Result {
    let branch = &run.command.branch;
    if expired(run)
        || git::push(prepared, c, branch, expected(run).unwrap_or_default())
            .await
            .is_err()
        || git::head(prepared, c, branch).await?.as_deref() != Some(&prepared.commit)
    {
        return report(
            http,
            c,
            run,
            failure(run, "uncertain", "publication_ref_uncertain"),
        )
        .await;
    }
    if run.command.revision_target.is_some() {
        return recover(http, c, run).await;
    }
    if let Some(outcome) = github::reconcile(http, c, &run.command, &prepared.commit).await? {
        return report(http, c, run, outcome).await;
    }
    // A final membership and ownership check cannot issue another write permit.
    let check = worker(http, c, run, &Request::Input).await?;
    if !check.authorized
        || check.command.as_ref() != Some(&run.command)
        || expired(run)
        || git::head(prepared, c, branch).await?.as_deref() != Some(&prepared.commit)
    {
        return report(
            http,
            c,
            run,
            failure(run, "uncertain", "publication_create_uncertain"),
        )
        .await;
    }
    let outcome = github::create(http, c, &run.command, &prepared.commit)
        .await
        .unwrap_or_else(|_| failure(run, "uncertain", "publication_create_uncertain"));
    report(http, c, run, outcome).await
}
