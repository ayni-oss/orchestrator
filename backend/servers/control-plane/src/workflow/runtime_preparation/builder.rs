//! One explicit release endorsement proposal. No task, model or workflow dispatch.
use super::{RequestContext, WorkflowGrpc, signing_update::publisher, upgrade, v1};
use crate::{
    builder_signing::{
        EXECUTOR_IMAGE, PATH, RELEASE_COMMIT, REPOSITORY, REPOSITORY_ID, TITLE, WORKFLOW,
    },
    workflow::repositories::github::Github,
};
use ayni_core::sha256_fingerprint;
use ayni_orchestrator_events::runtime_preparation::ADMITTED_AYNI_VERSION;
use ayni_orchestrator_workflow_postgres::store::repositories::Repository;
use tonic::Status;
use v1::{BuilderSigning, ReviewRepositoryUpgradeRequest as Source};

struct Candidate {
    review: BuilderSigning,
    tree: String,
    allowed: bool,
    repo: Repository,
    github: Github,
}

fn stale() -> Status {
    Status::aborted("The release, base or builder proposal changed. Inspect main and review again.")
}

fn proposal(source: Source, bot_login: String, bot_user_id: u64) -> BuilderSigning {
    let workflow_digest = sha256_fingerprint(WORKFLOW);
    let key = sha256_fingerprint(format!(
        "{REPOSITORY_ID}\n{RELEASE_COMMIT}\n{PATH}\n{workflow_digest}"
    ));
    BuilderSigning {
        source: Some(source),
        repository: REPOSITORY.into(),
        provider_repository_id: REPOSITORY_ID,
        branch: format!("ci/sign-builder-{}", &key[7..31]),
        title: TITLE.into(),
        bot_login,
        bot_user_id,
        path: PATH.into(),
        workflow: WORKFLOW.into(),
        workflow_digest,
        executor_image: EXECUTOR_IMAGE.into(),
        release_version: ADMITTED_AYNI_VERSION.into(),
        release_commit: RELEASE_COMMIT.into(),
    }
}

fn url() -> String {
    format!("https://github.com/{REPOSITORY}.git")
}

async fn candidate(
    service: &WorkflowGrpc,
    context: &RequestContext,
    input: Source,
    preview: bool,
) -> Result<Candidate, Status> {
    if input.base_branch != "main" || input.expected_commit_sha != RELEASE_COMMIT {
        return Err(stale());
    }
    let repo = upgrade::attached(service, context, &input, &url()).await?;
    if repo.provider_repository_id != REPOSITORY_ID
        || repo.full_name != REPOSITORY
        || repo.default_branch != "main"
        || repo.private
    {
        return Err(stale());
    }
    let inspected = service
        .store
        .get_runtime_inspection_by_id(&input.inspection_id)
        .await
        .map_err(|e| context.store(&e))?;
    let result = upgrade::checked(&input, &inspected)?;
    if result.ayni_version != ADMITTED_AYNI_VERSION
        || result
            .findings
            .iter()
            .any(|finding| finding.code == "ayni_version_unsupported")
    {
        return Err(stale());
    }
    let source = service
        .store
        .repository_source(&repo.connection_id, input.expected_connection_revision)
        .await
        .map_err(|e| context.store(&e))?;
    let unavailable = |_| {
        Status::unavailable("Could not verify the installed GitHub App or released Ayni source.")
    };
    let github = Github::new(&source).map_err(unavailable)?;
    let (bot_login, bot_user_id, writable) = github
        .builder_author(repo.installation_id)
        .await
        .map_err(unavailable)?;
    let allowed = writable
        && crate::publication_authority::target_for(&input.workspace_id, &url(), &repo.id)
            .is_some_and(|app| {
                app.bot_login == bot_login && app.bot_user_id == bot_user_id.to_string()
            });
    // Replays after a merge can recover the exact signed PR. The publisher
    // rechecks the live main head before it makes any writes.
    let frozen = github
        .builder_source(repo.installation_id, preview)
        .await
        .map_err(|reason| {
            if reason == "github_source_changed" {
                stale()
            } else {
                unavailable(reason)
            }
        })?;
    for (path, digest) in [
        (".ayni.toml", &result.policy_digest),
        (".ayni.lock", &result.lock_digest),
    ] {
        let bytes = github
            .frozen_blob(&frozen, path)
            .await
            .map_err(unavailable)?
            .ok_or_else(stale)?;
        if sha256_fingerprint(bytes) != *digest {
            return Err(stale());
        }
    }
    Ok(Candidate {
        review: proposal(input, bot_login, bot_user_id),
        tree: frozen.tree_sha,
        allowed,
        repo,
        github,
    })
}

pub(super) async fn review(
    service: &WorkflowGrpc,
    context: &RequestContext,
    input: Source,
) -> Result<v1::ReviewBuilderSigningResponse, Status> {
    let candidate = candidate(service, context, input, true).await?;
    Ok(v1::ReviewBuilderSigningResponse {
        review: Some(candidate.review),
        publication_allowed: candidate.allowed,
    })
}

fn denied() -> Status {
    Status::permission_denied(
        "Check the Ayni publication binding and the App's contents, pull requests and workflows grants.",
    )
}

fn authorize(
    expected: &BuilderSigning,
    approved: &BuilderSigning,
    allowed: bool,
) -> Result<(), Status> {
    if approved != expected {
        return Err(stale());
    }
    if !allowed {
        return Err(denied());
    }
    Ok(())
}

pub(super) async fn open(
    service: &WorkflowGrpc,
    context: &RequestContext,
    approved: BuilderSigning,
) -> Result<v1::OpenRepositoryUpgradeResponse, Status> {
    let input = approved.source.as_ref().ok_or_else(stale)?;
    let current = candidate(service, context, input.clone(), false).await?;
    authorize(&current.review, &approved, current.allowed)?;
    if upgrade::attached(service, context, input, &url()).await? != current.repo {
        return Err(stale());
    }
    let token = current
        .github
        .builder_token(
            current.repo.installation_id,
            &approved.bot_login,
            approved.bot_user_id,
        )
        .await
        .map_err(|_| denied())?;
    if upgrade::attached(service, context, input, &url()).await? != current.repo {
        return Err(stale());
    }
    publisher::upgrade::open_builder(&approved, &current.tree, token).await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_workflow_authority_is_required_even_on_replay() {
        let source = Source {
            expected_commit_sha: RELEASE_COMMIT.into(),
            base_branch: "main".into(),
            ..Default::default()
        };
        let approved = proposal(source.clone(), "app[bot]".into(), 17);
        assert!(authorize(&approved, &approved, true).is_ok());
        assert!(authorize(&approved, &approved, false).is_err());
        let mut other = approved.clone();
        other.workflow.push_str("# changed");
        other.workflow_digest = sha256_fingerprint(&other.workflow);
        assert!(authorize(&approved, &other, true).is_err());
        let mut new_review = proposal(
            Source {
                inspection_id: "another".into(),
                ..source
            },
            "app[bot]".into(),
            17,
        );
        assert_eq!(new_review.branch, approved.branch);
        assert!(authorize(&new_review, &approved, true).is_err());
        new_review.source.clone_from(&approved.source);
        new_review.bot_user_id += 1;
        assert!(authorize(&new_review, &approved, true).is_err());
    }
}
