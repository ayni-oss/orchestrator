//! Review a lock-only draft PR before the repository has a compatible runtime.
use super::super::validation::digest;
use super::{Cli, Error, Result, Runtimes, Value, inspect, json, setup, v1};
use ayni_orchestrator_events::runtime_preparation::ADMITTED_AYNI_VERSION;
use v1::{OpenRepositoryUpgradeRequest as Open, RepositoryUpgrade as Upgrade};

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
    let snapshot = setup::Snapshot::read(c, selector).await?;
    if let Some(result) = preflight(&snapshot.target, &snapshot.input)? {
        if c.args.flag("approve") {
            return Err(Error::conflict(
                "Ayni is already current. No upgrade can be approved.",
            ));
        }
        return Ok(result);
    }
    let response = Runtimes::new(c.channel.clone())
        .review_repository_upgrade(snapshot.request.clone())
        .await?
        .into_inner();
    let review = response
        .review
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing upgrade review."))?;
    check_review(review, &snapshot)?;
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
    if ayni_environment::staged::supports_runtime_version(&input.ayni_version) {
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

fn check_review(review: &Upgrade, snapshot: &setup::Snapshot) -> Result<()> {
    snapshot.check(
        review.source.as_ref(),
        &review.repository,
        review.provider_repository_id,
        &review.branch,
    )?;
    let input = &snapshot.input;
    if review.from_version != input.ayni_version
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
    setup::authorize(
        c,
        ACTION,
        &preview(review, allowed),
        allowed,
        &review.bot_login,
        review.bot_user_id,
    )
}

async fn publish(c: &mut Cli, request: &Open) -> Result<Value> {
    let review = request
        .review
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing approved upgrade."))?;
    let source = setup::approved_source(c, review.source.as_ref())?;
    c.begin(METHOD, request)?;
    let receipt = Runtimes::new(c.channel.clone())
        .open_repository_upgrade(request.clone())
        .await?
        .into_inner();
    let mut result = setup::finish(
        c,
        METHOD,
        "upgrade",
        source,
        &review.repository,
        &review.branch,
        &receipt,
    )?;
    result["proposed_lock_digest"] = json!(review.proposed_lock_digest);
    result["next"] =
        json!("After maintainer merge, inspect the new base head before preparing its runtime.");
    Ok(result)
}

#[cfg(test)]
#[path = "upgrade_tests.rs"]
mod tests;
