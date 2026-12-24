//! A version-only lock upgrade is a setup operation, before any runtime or coding task.
use super::{
    RequestContext, WorkflowGrpc,
    signing_update::{lock, publisher},
    v1,
};
use crate::workflow::repositories::{github::Github, runtime_source_inputs, signing_pull_access};
use ayni_core::{EnvironmentLock, sha256_fingerprint};
use ayni_orchestrator_events::{
    runtime_preparation::ADMITTED_AYNI_VERSION, task_publication::base_branch,
};
use ayni_orchestrator_workflow_postgres::store::{
    repositories::Repository,
    repository_inspections::{Inspection, InspectionResult},
};
use std::time::Duration;
use tonic::Status;

type Source = v1::ReviewRepositoryUpgradeRequest;
struct Candidate {
    review: v1::RepositoryUpgrade,
    lock: String,
    tree: String,
    allowed: bool,
}

fn stale() -> Status {
    Status::aborted("The inspected source or upgrade changed. Inspect the base and review again.")
}

pub(super) fn checked<'a>(
    input: &Source,
    inspected: &'a Inspection,
) -> Result<&'a InspectionResult, Status> {
    let result = inspected.result.as_ref().ok_or_else(stale)?;
    if (
        inspected.id.as_str(),
        inspected.repository_id.as_str(),
        inspected.commit_sha.as_str(),
        inspected.connection_revision,
    ) != (
        input.inspection_id.as_str(),
        input.repository_id.as_str(),
        input.expected_commit_sha.as_str(),
        input.expected_connection_revision,
    ) || inspected.state != "completed"
        || result.findings.iter().any(|finding| {
            !matches!(
                finding.code.as_str(),
                "adapter_discovery_pending"
                    | "runtime_verification_pending"
                    | "ayni_version_unsupported"
            )
        })
    {
        return Err(stale());
    }
    Ok(result)
}

pub(super) async fn attached(
    service: &WorkflowGrpc,
    context: &RequestContext,
    input: &Source,
    url: &str,
) -> Result<Repository, Status> {
    let (repo, revision) = service
        .store
        .publication_repository(
            &input.workspace_id,
            &input.project_id,
            &input.repository_id,
            url,
        )
        .await
        .map_err(|e| context.store(&e))?;
    if revision != input.expected_connection_revision {
        return Err(stale());
    }
    Ok(repo)
}

fn branch(input: &Source, digest: &str) -> String {
    let identity = sha256_fingerprint(format!(
        "{}\n{}\n{}\n{digest}",
        input.repository_id, input.base_branch, input.expected_commit_sha
    ));
    format!("chore/ayni-upgrade-{}", &identity[7..31])
}

async fn candidate(
    service: &WorkflowGrpc,
    context: &RequestContext,
    input: Source,
    preview: bool,
) -> Result<Candidate, Status> {
    let base = base_branch(&format!("refs/heads/{}", input.base_branch))
        .ok_or_else(|| Status::invalid_argument("The target branch is invalid."))?;
    let inspected = service
        .store
        .get_runtime_inspection_by_id(&input.inspection_id)
        .await
        .map_err(|e| context.store(&e))?;
    let result = checked(&input, &inspected)?;
    let snapshot = service
        .store
        .repository_readiness(&input.workspace_id, &input.project_id, &input.repository_id)
        .await
        .map_err(|e| context.store(&e))?;
    let repo = attached(service, context, &input, &snapshot.repository_url).await?;
    let source = service
        .store
        .repository_source(&repo.connection_id, input.expected_connection_revision)
        .await
        .map_err(|e| context.store(&e))?;
    let unavailable =
        |_| Status::unavailable("Could not verify the installed GitHub App and base branch.");
    let github = Github::new(&source).map_err(unavailable)?;
    let (bot_login, bot_user_id, writable) = github
        .upgrade_author(repo.installation_id, repo.provider_repository_id)
        .await
        .map_err(unavailable)?;
    let allowed = writable
        && crate::publication_authority::target_for(
            &input.workspace_id,
            &snapshot.repository_url,
            &repo.id,
        )
        .is_some_and(|app| {
            app.bot_login == bot_login && app.bot_user_id == bot_user_id.to_string()
        });
    let inputs = tokio::time::timeout(
        Duration::from_secs(30),
        runtime_source_inputs(&source, &repo, &inspected.commit_sha),
    )
    .await
    .map_err(|_| Status::unavailable("Reading the inspected commit timed out."))?
    .map_err(|_| {
        Status::failed_precondition("Cannot verify the committed policy, lock and inputs.")
    })?;
    // On replay, the publisher can recover a signed PR after merge. All
    // writes still require the exact head, checked at the GitHub boundary.
    if preview {
        let (actual, commit) = github
            .default_commit(repo.installation_id, repo.provider_repository_id, &base)
            .await
            .map_err(unavailable)?;
        if actual != base || commit != input.expected_commit_sha {
            return Err(stale());
        }
    }
    if sha256_fingerprint(&inputs.policy) != result.policy_digest
        || sha256_fingerprint(&inputs.lock) != result.lock_digest
    {
        return Err(stale());
    }
    let old: EnvironmentLock = serde_json::from_slice(&inputs.lock).map_err(|_| stale())?;
    if old.fingerprint() != result.lock_fingerprint || old.ayni_version() != result.ayni_version {
        return Err(stale());
    }
    let lock = lock::upgrade(&inputs.policy, &inputs.lock).map_err(Status::failed_precondition)?;
    let proposed: EnvironmentLock = serde_json::from_str(&lock).map_err(|_| stale())?;
    let proposed_lock_digest = sha256_fingerprint(&lock);
    let review = v1::RepositoryUpgrade {
        branch: branch(&input, &proposed_lock_digest),
        source: Some(input),
        repository: repo.full_name,
        provider_repository_id: repo.provider_repository_id,
        from_version: result.ayni_version.clone(),
        to_version: proposed.ayni_version().into(),
        policy_digest: result.policy_digest.clone(),
        lock_digest: result.lock_digest.clone(),
        lock_fingerprint: result.lock_fingerprint.clone(),
        proposed_lock_digest,
        proposed_lock_fingerprint: proposed.fingerprint().into(),
        title: format!("chore(runtime): upgrade the managed lock to Ayni {ADMITTED_AYNI_VERSION}"),
        bot_login,
        bot_user_id,
    };
    Ok(Candidate {
        review,
        tree: inputs.tree_sha,
        lock,
        allowed,
    })
}

pub(super) fn detail(context: &RequestContext, status: Status) -> Status {
    if !status.details().is_empty() {
        return status;
    }
    let reason = match status.code() {
        tonic::Code::FailedPrecondition => v1::ErrorReason::FailedPrecondition,
        tonic::Code::InvalidArgument => v1::ErrorReason::InvalidInput,
        tonic::Code::Aborted => v1::ErrorReason::TaskReviewChanged,
        tonic::Code::Unavailable => v1::ErrorReason::RepositorySourceUnavailable,
        _ => return status,
    };
    context.status(status.code(), reason, status.message())
}

pub(super) async fn review(
    service: &WorkflowGrpc,
    context: &RequestContext,
    input: Source,
) -> Result<v1::ReviewRepositoryUpgradeResponse, Status> {
    let candidate = candidate(service, context, input, true).await?;
    Ok(v1::ReviewRepositoryUpgradeResponse {
        review: Some(candidate.review),
        publication_allowed: candidate.allowed,
    })
}

pub(super) async fn open(
    service: &WorkflowGrpc,
    context: &RequestContext,
    approved: v1::RepositoryUpgrade,
) -> Result<v1::OpenRepositoryUpgradeResponse, Status> {
    let input = approved.source.as_ref().ok_or_else(stale)?;
    let candidate = candidate(service, context, input.clone(), false).await?;
    if candidate.review != approved {
        return Err(stale());
    }
    let denied = || {
        Status::permission_denied(
            "Configure the matching publication target and GitHub App write permissions.",
        )
    };
    if !candidate.allowed {
        return Err(denied());
    }
    let url = format!("https://github.com/{}.git", approved.repository);
    let repo = attached(service, context, input, &url).await?;
    if repo.provider_repository_id != approved.provider_repository_id {
        return Err(stale());
    }
    let source = service
        .store
        .repository_source(&repo.connection_id, input.expected_connection_revision)
        .await
        .map_err(|e| context.store(&e))?;
    let token = signing_pull_access(&source, &repo, true)
        .await
        .map_err(|_| denied())?
        .token
        .ok_or_else(denied)?;
    if attached(service, context, input, &url).await? != repo {
        return Err(stale());
    }
    publisher::upgrade::open(&approved, &candidate.tree, &candidate.lock, token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_workflow_postgres::store::repository_inspections::Finding;

    #[test]
    fn only_a_version_blocker_may_survive_inspection() {
        let mut input = Source {
            expected_connection_revision: 3,
            ..Source::default()
        };
        let mut inspection = Inspection {
            id: String::new(),
            idempotency_key: String::new(),
            repository_id: String::new(),
            connection_revision: 3,
            commit_sha: String::new(),
            state: "completed".into(),
            safe_reason: String::new(),
            accepted_at_unix_ms: 1,
            updated_at_unix_ms: 2,
            result: None,
        };
        assert!(checked(&input, &inspection).is_err());
        let mut result = InspectionResult {
            policy_digest: String::new(),
            lock_digest: String::new(),
            lock_fingerprint: String::new(),
            ayni_version: "0.17.1".into(),
            lock_schema: String::new(),
            tools: vec![],
            trust_key_ids: vec![],
            trusted_public_keys: std::collections::BTreeMap::new(),
            findings: vec![Finding {
                code: "ayni_version_unsupported".into(),
                path: ".ayni.lock".into(),
                action: String::new(),
            }],
        };
        inspection.result = Some(result.clone());
        assert!(checked(&input, &inspection).is_ok());
        input.expected_connection_revision = 4;
        assert!(checked(&input, &inspection).is_err());
        input.expected_connection_revision = 3;
        let original = branch(&input, "digest");
        input.expected_commit_sha = "b".repeat(40);
        assert!(checked(&input, &inspection).is_err());
        assert_ne!(original, branch(&input, "digest"));
        inspection.commit_sha.clone_from(&input.expected_commit_sha);
        result.findings[0].code = "locked_input_digest_mismatch".into();
        inspection.result = Some(result);
        assert!(checked(&input, &inspection).is_err());
    }
}
