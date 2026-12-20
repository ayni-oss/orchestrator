//! Review a lock-only draft PR before the repository has a compatible runtime.
use super::super::validation::{digest, valid_bot};
use super::{Cli, Error, Result, Runtimes, Value, inspect, json, v1};
use ayni_orchestrator_events::{
    runtime_preparation::ADMITTED_AYNI_VERSION,
    task_publication::{base_branch, oid},
};
use v1::{
    OpenRepositoryUpgradeRequest as Open, OpenRepositoryUpgradeResponse as Receipt,
    RepositoryUpgrade as Upgrade, ReviewRepositoryUpgradeRequest as Review,
};

const METHOD: &str = "OpenRepositoryUpgrade";
const ACTION: &str = "repo upgrade";

pub(super) async fn execute(c: &mut Cli, selector: &str) -> Result<Value> {
    if let Some(saved) = c.pending::<Open>(METHOD)? {
        if c.args.flag("approve")
            && let Some(review) = &saved.review
        {
            c.approve(ACTION, &preview(review, true))?;
        }
        return publish(c, &saved).await;
    }
    if selector.trim().is_empty() {
        return Err(Error::usage("Use repo upgrade REPO --base BRANCH."));
    }
    if c.state.workspace.is_empty() || c.state.project.is_empty() {
        return Err(Error::usage(
            "Select a workspace and project before upgrading.",
        ));
    }
    let source = inspect::source(c, selector).await?;
    let inspection = inspect::latest(c, &source.repository.id)
        .await?
        .ok_or_else(|| Error::blocked("Run repo inspect for this branch before upgrading."))?;
    let input = inspect::completed(&source, &inspection)?;
    if let Some(result) = preflight(&source, input)? {
        if c.args.flag("approve") {
            return Err(Error::conflict(
                "Ayni is already current. No upgrade can be approved.",
            ));
        }
        return Ok(result);
    }
    let request = Review {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        repository_id: source.repository.id.clone(),
        inspection_id: inspection.id.clone(),
        expected_connection_revision: source.revision,
        base_branch: source.branch,
        expected_commit_sha: source.commit,
    };
    let response = Runtimes::new(c.channel.clone())
        .review_repository_upgrade(request.clone())
        .await?
        .into_inner();
    let review = response
        .review
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing upgrade review."))?;
    check_review(review, &request, &source.repository, input)?;
    if let Some(result) = authorize(c, review, response.publication_allowed)? {
        return Ok(result);
    }
    publish(
        c,
        &Open {
            review: response.review,
        },
    )
    .await
}

fn preflight(
    source: &inspect::Source,
    input: &v1::RepositoryInspectionResult,
) -> Result<Option<Value>> {
    if input.ayni_version == ADMITTED_AYNI_VERSION {
        let blocked = inspect::blocked(input, false);
        return Ok(Some(json!({
            "action":ACTION, "state":"already_current", "approvalRequired":false,
            "repository":source.repository.full_name, "repository_id":source.repository.id,
            "base_branch":source.branch, "commit":source.commit, "version":input.ayni_version,
            "policy_digest":input.policy_digest, "lock_digest":input.lock_digest,
            "lock_fingerprint":input.lock_fingerprint, "static_blocked":blocked,
            "findings":input.findings,
            "next":if blocked {"Resolve the static findings and inspect again."}
                else {"Use repo prepare to review runtime acquisition."}
        })));
    }
    if input.ayni_version.is_empty() || inspect::blocked(input, true) {
        return Err(Error::blocked(
            "Resolve the static inspection findings shown by repo status before upgrading. An unsupported Ayni version alone is allowed.",
        ));
    }
    Ok(None)
}

fn check_review(
    review: &Upgrade,
    request: &Review,
    repository: &v1::Repository,
    input: &v1::RepositoryInspectionResult,
) -> Result<()> {
    if review.source.as_ref() != Some(request)
        || review.repository != repository.full_name
        || review.provider_repository_id != repository.provider_repository_id
        || review.provider_repository_id == 0
        || review.from_version != input.ayni_version
        || review.to_version != ADMITTED_AYNI_VERSION
        || review.policy_digest != input.policy_digest
        || review.lock_digest != input.lock_digest
        || review.lock_fingerprint != input.lock_fingerprint
    {
        return Err(Error::conflict(
            "Upgrade review differs from the inspected source or admitted Ayni version.",
        ));
    }
    if !digest(&review.proposed_lock_digest)
        || !digest(&review.proposed_lock_fingerprint)
        || review.proposed_lock_digest == review.lock_digest
        || review.proposed_lock_fingerprint == review.lock_fingerprint
        || base_branch(&format!("refs/heads/{}", review.branch)).is_none()
        || review.branch == request.base_branch
        || review.title.trim().is_empty()
    {
        return Err(Error::invalid(
            "Invalid proposed lock or pull request destination.",
        ));
    }
    Ok(())
}

fn preview(review: &Upgrade, allowed: bool) -> Value {
    json!({
        "action":"Publish a signed GitHub App commit changing only .ayni.lock and open or recover its draft pull request. GitHub workflows may run. Orchestrator skips model calls, runtime preparation and merging.",
        "source":review.source, "repository":review.repository,
        "provider_repository_id":review.provider_repository_id,
        "from_version":review.from_version, "to_version":review.to_version,
        "policy_unchanged":true, "policy_digest":review.policy_digest,
        "lock_digest":review.lock_digest, "lock_fingerprint":review.lock_fingerprint,
        "proposed_lock_digest":review.proposed_lock_digest,
        "proposed_lock_fingerprint":review.proposed_lock_fingerprint,
        "branch":review.branch, "title":review.title, "bot_login":review.bot_login,
        "bot_user_id":review.bot_user_id, "publication_allowed":allowed,
    })
}

fn authorize(c: &Cli, review: &Upgrade, allowed: bool) -> Result<Option<Value>> {
    let value = preview(review, allowed);
    if !allowed {
        let next = "Check the project's publication binding and the GitHub App's write permissions before approving this upgrade.";
        if c.args.flag("approve") {
            return Err(Error::blocked(next));
        }
        return Ok(Some(json!({
            "action":ACTION, "state":"publication_blocked", "approvalRequired":false,
            "review":value, "next":next,
        })));
    }
    if !valid_bot(&review.bot_login, &review.bot_user_id.to_string()) {
        return Err(Error::invalid(
            "Missing or invalid GitHub App publication identity.",
        ));
    }
    if !c.approve(ACTION, &value)? {
        return c.preview(ACTION, &value).map(Some);
    }
    Ok(None)
}

async fn publish(c: &mut Cli, request: &Open) -> Result<Value> {
    let review = request
        .review
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing approved upgrade."))?;
    let source = review
        .source
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing approved source."))?;
    if source.workspace_id != c.state.workspace || source.project_id != c.state.project {
        return Err(Error::conflict("Upgrade belongs to a different project."));
    }
    c.begin(METHOD, request)?;
    let receipt = Runtimes::new(c.channel.clone())
        .open_repository_upgrade(request.clone())
        .await?
        .into_inner();
    check_receipt(review, &receipt)?;
    c.state.repository.clone_from(&source.repository_id);
    c.state
        .receipts
        .insert("upgrade".into(), receipt.url.clone());
    c.state
        .receipts
        .insert("upgrade_head".into(), receipt.head_sha.clone());
    c.finish(METHOD)?;
    Ok(json!({
        "repository":review.repository, "repository_id":source.repository_id,
        "base_branch":source.base_branch, "commit":source.expected_commit_sha,
        "url":receipt.url, "head_sha":receipt.head_sha, "branch":receipt.branch,
        "state":receipt.state, "proposed_lock_digest":review.proposed_lock_digest,
        "next":"After maintainer merge, inspect the new base head before preparing its runtime."
    }))
}

fn check_receipt(review: &Upgrade, receipt: &Receipt) -> Result<()> {
    let prefix = format!("https://github.com/{}/pull/", review.repository);
    let valid_url = receipt.url.strip_prefix(&prefix).is_some_and(|number| {
        number
            .parse::<u64>()
            .is_ok_and(|id| id > 0 && id.to_string() == number)
    });
    if !valid_url
        || receipt.branch != review.branch
        || !oid(&receipt.head_sha)
        || !matches!(
            receipt.state.as_str(),
            "draft" | "open" | "closed" | "merged"
        )
    {
        return Err(Error::conflict(
            "Pull request receipt differs from the reviewed destination.",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
