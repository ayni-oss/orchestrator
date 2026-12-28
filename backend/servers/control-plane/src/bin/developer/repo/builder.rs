//! A fixed, reviewable workflow proposal for the existing Ayni release.
//! Publishing its draft never dispatches the workflow.
use super::super::validation::{digest, valid_bot};
use super::{Cli, Error, Result, Runtimes, Value, json, setup, v1};
use ayni_core::sha256_fingerprint;
use ayni_orchestrator_control_plane::builder_signing::{
    EXECUTOR_IMAGE, PATH, RELEASE_COMMIT, REPOSITORY, REPOSITORY_ID, TITLE, WORKFLOW,
};
use ayni_orchestrator_events::runtime_preparation::ADMITTED_AYNI_VERSION;
use v1::{BuilderSigning, OpenBuilderSigningRequest as Open, ReviewBuilderSigningRequest};

const METHOD: &str = "OpenBuilderSigning";
const ACTION: &str = "repo review-builder";

pub(super) async fn execute(c: &mut Cli, selector: &str) -> Result<Value> {
    if let Some(saved) = c.pending::<Open>(METHOD)? {
        return publish(c, &saved).await;
    }
    let snapshot = setup::Snapshot::read(c, selector).await?;
    check_target(&snapshot)?;
    let response = Runtimes::new(c.channel.clone())
        .review_builder_signing(ReviewBuilderSigningRequest {
            source: Some(snapshot.request.clone()),
        })
        .await?
        .into_inner();
    let review = response
        .review
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing builder workflow review."))?;
    snapshot.check(
        review.source.as_ref(),
        &review.repository,
        review.provider_repository_id,
        &review.branch,
    )?;
    check_proposal(review)?;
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

fn check_target(snapshot: &setup::Snapshot) -> Result<()> {
    if snapshot.target.repository.full_name != REPOSITORY
        || snapshot.target.repository.provider_repository_id != REPOSITORY_ID
        || snapshot.request.base_branch != "main"
    {
        return Err(Error::usage(
            "Only ayni-oss/ayni on main supports this proposal.",
        ));
    }
    if snapshot.request.expected_commit_sha != RELEASE_COMMIT
        || snapshot.input.ayni_version != ADMITTED_AYNI_VERSION
        || !digest(&snapshot.input.lock_digest)
    {
        return Err(Error::blocked(
            "The inspected main head and lock must match the admitted Ayni release. Review the current release and inspect main again.",
        ));
    }
    Ok(())
}

fn check_proposal(review: &BuilderSigning) -> Result<()> {
    if review.repository != REPOSITORY
        || review.provider_repository_id != REPOSITORY_ID
        || review
            .source
            .as_ref()
            .is_none_or(|s| s.base_branch != "main" || s.expected_commit_sha != RELEASE_COMMIT)
        || review.title != TITLE
        || review.release_version != ADMITTED_AYNI_VERSION
        || review.release_commit != RELEASE_COMMIT
        || review.executor_image != EXECUTOR_IMAGE
    {
        return Err(Error::conflict(
            "Builder review differs from the admitted release.",
        ));
    }
    // A matching server-supplied digest alone cannot authorize arbitrary workflow code.
    if review.path != PATH
        || review.workflow != WORKFLOW
        || review.workflow_digest != sha256_fingerprint(WORKFLOW)
    {
        return Err(Error::conflict(
            "Review differs from the fixed builder signing workflow.",
        ));
    }
    Ok(())
}

fn workflow_diff() -> String {
    let mut diff = format!(
        "diff --git a/{PATH} b/{PATH}\nnew file mode 100644\n--- /dev/null\n+++ b/{PATH}\n@@ -0,0 +1,{} @@\n",
        WORKFLOW.lines().count()
    );
    for line in WORKFLOW.split_inclusive('\n') {
        diff.push('+');
        diff.push_str(line);
    }
    if !WORKFLOW.ends_with('\n') {
        diff.push_str("\n\\ No newline at end of file\n");
    }
    diff
}

fn preview(review: &BuilderSigning, allowed: bool) -> Value {
    json!({
        "action":"Use the GitHub App to publish a signed commit adding one workflow and open or recover its draft PR. Existing GitHub Actions may run. This approval does not merge, dispatch a workflow or sign any release artifact.",
        "required_permissions":{"workflows":"write", "contents":"write", "pull_requests":"write"},
        "after_merge":"A maintainer can separately dispatch the workflow to verify and sign the existing builder manifests and index. Check the resulting signatures independently before runtime preparation.",
        "source":review.source, "repository":review.repository,
        "provider_repository_id":review.provider_repository_id,
        "branch":review.branch, "title":review.title, "bot_login":review.bot_login,
        "bot_user_id":review.bot_user_id, "publication_allowed":allowed,
        "path":review.path, "workflow":review.workflow, "workflow_digest":review.workflow_digest,
        "workflow_diff":workflow_diff(), "executor_image":review.executor_image,
        "release_version":review.release_version, "release_commit":review.release_commit,
    })
}

fn authorize(c: &Cli, review: &BuilderSigning, allowed: bool) -> Result<Option<Value>> {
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
        .ok_or_else(|| Error::invalid("Missing approved builder workflow."))?;
    let source = setup::approved_source(c, review.source.as_ref())?;
    check_proposal(review)?;
    if !valid_bot(&review.bot_login, &review.bot_user_id.to_string()) {
        return Err(Error::invalid("Missing approved GitHub App identity."));
    }
    if c.args.flag("approve") {
        c.approve(ACTION, &preview(review, true))?;
    }
    c.begin(METHOD, request)?;
    let receipt = Runtimes::new(c.channel.clone())
        .open_builder_signing(request.clone())
        .await?
        .into_inner()
        .pull_request
        .ok_or_else(|| Error::invalid("Missing builder workflow pull request receipt."))?;
    let mut result = setup::finish(
        c,
        METHOD,
        "builder_signing",
        source,
        &review.repository,
        &review.branch,
        &receipt,
    )?;
    result["workflow_digest"] = json!(review.workflow_digest);
    result["executor_image"] = json!(review.executor_image);
    result["next"] = json!(match receipt.state.as_str() {
        "closed" =>
            "The PR closed without merging. Review its history before choosing another proposal.",
        "merged" =>
            "Confirm the merged workflow. Manual dispatch and signature verification remain separate steps.",
        _ =>
            "Review the PR. Merge, manual dispatch and builder signature verification remain separate steps.",
    });
    Ok(result)
}

#[cfg(test)]
#[path = "builder_tests.rs"]
mod tests;
