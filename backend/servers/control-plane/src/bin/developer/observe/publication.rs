use super::{Cli, Error, Result, attempt, evidence, selection, v1};
use ayni_orchestrator_control_plane::publication_review::{Frozen, compare_preview, review};
use serde_json::{Value, json};

const START: &str = "StartTaskPublication";
const CANCEL_RUN: &str = "CancelTaskExecution";
const CANCEL_PUBLICATION: &str = "CancelTaskPublication";
const SIGNING: &str = "The product publisher adds DCO sign-off without a cryptographic signature.";
const EXPORT: &str = "This repository requires signed delivery. Export with diff --output change.patch and evidence --output evidence.json for maintainer review and signing.";

fn requires_signature(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    let name = url.trim_end_matches('/').trim_end_matches(".git");
    matches!(
        name,
        "https://github.com/ayni-oss/ayni" | "https://github.com/ayni-oss/orchestrator"
    )
}

fn effect(run: &v1::TaskAttempt) -> Result<&'static str> {
    if let Some(previous) = &run.publication {
        if run.revision_target.is_some()
            && previous.state == "blocked"
            && previous.safe_reason == "publication_identity_conflict"
            && !previous.commit_sha.is_empty()
        {
            return Ok("Recheck the original PR update against GitHub without pushing again.");
        }
        return Err(Error::blocked(format!(
            "Publication is {}. Check status before taking any further action.",
            previous.state
        )));
    }
    if run.state != "completed"
        || run.patch.is_empty()
        || run.quality.as_ref().is_none_or(|q| q.state != "passed")
    {
        return Err(Error::blocked(
            "Publication needs a completed run, a nonempty patch and passing managed quality. Inspect status, diff and quality.",
        ));
    }
    Ok(if run.revision_target.is_some() {
        "Push the reviewed change to the existing pull request."
    } else {
        "Push the reviewed change to GitHub and open a draft pull request."
    })
}

fn check_review(
    selected: &v1::GetTaskAttemptRequest,
    run: &v1::TaskAttempt,
    frozen: &Frozen,
) -> Result<()> {
    let request = &frozen.request;
    let digests = (
        &request.expected_patch_digest,
        &request.expected_quality_digest,
    );
    if request.workspace_id != selected.workspace_id
        || request.project_id != selected.project_id
        || request.conversation_id != selected.conversation_id
        || request.task_id != selected.task_id
        || request.attempt_id != selected.attempt_id
        || digests != (&run.patch_digest, &run.quality_digest)
        || frozen.source_commit != run.source_commit
        || frozen.existing_pr_number != run.revision_target.as_ref().map(|target| target.pr_number)
    {
        return Err(Error::conflict(
            "Publication review changed. Inspect the selected attempt again.",
        ));
    }
    Ok(())
}

pub(super) async fn publish(c: &mut Cli) -> Result<Value> {
    if let Some(request) = c.pending(START)? {
        return start(c, request).await;
    }
    let selected = selection(c)?;
    let run = attempt(c).await?;
    evidence::check_bytes(&run)?;
    let effect = effect(&run)?;
    // Detect protected destinations even when the deployment is bound to
    // another repository and cannot produce a publication preview.
    let task = c
        .workflow()
        .get_task(v1::GetTaskRequest {
            workspace_id: selected.workspace_id.clone(),
            project_id: selected.project_id.clone(),
            conversation_id: selected.conversation_id.clone(),
            task_id: selected.task_id.clone(),
        })
        .await?
        .into_inner()
        .task
        .ok_or_else(|| Error::invalid("Missing admitted task."))?;
    let spec = task
        .specification
        .ok_or_else(|| Error::invalid("Missing task specification."))?;
    if requires_signature(&spec.repository) {
        if c.args.flag("approve") {
            return Err(Error::blocked(format!("{SIGNING} {EXPORT}")));
        }
        return Ok(
            json!({"blocked":true, "repository":spec.repository, "sourceRef":spec.source_ref,
            "sourceCommit":run.source_commit, "patchDigest":run.patch_digest,
            "qualityDigest":run.quality_digest, "signing":SIGNING,"reason":EXPORT}),
        );
    }
    let mut client = c.workflow();
    let key = format!(
        "publish-{}-{}",
        run.attempt_id,
        run.publication.as_ref().map_or(0, |p| p.generation)
    );
    let frozen = review(&mut client, selected.clone(), &key).await?;
    check_review(&selected, &run, &frozen)?;
    if frozen.repository != spec.repository
        || frozen.source_ref != spec.source_ref
        || requires_signature(&frozen.repository)
    {
        return Err(Error::conflict(
            "Publication destination differs from the approved task or requires a signature.",
        ));
    }
    let preview = json!({"effect":effect, "review":frozen, "signing":SIGNING,
        "patch":run.patch, "acceptance":"Review behavior manually. Managed quality alone does not establish acceptance."});
    if !c.approve("publish", &preview)? {
        return c.preview("publish", &preview);
    }
    let latest = review(&mut client, selected, &key).await?;
    compare_preview(&frozen, &latest)?;
    start(c, frozen.request).await
}

async fn start(c: &mut Cli, request: v1::StartTaskPublicationRequest) -> Result<Value> {
    c.begin(START, &request)?;
    let receipt = c
        .workflow()
        .start_task_publication(request)
        .await?
        .into_inner()
        .receipt
        .ok_or_else(|| Error::invalid("Missing publication receipt."))?;
    c.finish(START)?;
    Ok(
        json!({"receipt":receipt,"next":"Use watch to confirm the PR URL and head. This receipt only acknowledges the request."}),
    )
}

pub(super) async fn cancel(c: &mut Cli) -> Result<Value> {
    if let Some(req) = c.pending(CANCEL_RUN)? {
        return stop_run(c, req).await;
    }
    if let Some(req) = c.pending(CANCEL_PUBLICATION)? {
        return stop_publication(c, req).await;
    }
    let target = selection(c)?;
    let run = attempt(c).await?;
    let publication = c.args.flag("publication");
    let effect = cancellation(&run, publication)?;
    let preview = json!({"effect":effect,"target":target,"sourceCommit":run.source_commit,
        "generation":run.generation,"publication":run.publication});
    if !c.approve("cancel", &preview)? {
        return c.preview("cancel", &preview);
    }
    if publication {
        stop_publication(
            c,
            v1::CancelTaskPublicationRequest {
                workspace_id: target.workspace_id,
                project_id: target.project_id,
                conversation_id: target.conversation_id,
                task_id: target.task_id,
                attempt_id: target.attempt_id,
                idempotency_key: Cli::key(),
            },
        )
        .await
    } else {
        stop_run(
            c,
            v1::CancelTaskExecutionRequest {
                workspace_id: target.workspace_id,
                project_id: target.project_id,
                conversation_id: target.conversation_id,
                task_id: target.task_id,
                attempt_id: target.attempt_id,
                idempotency_key: Cli::key(),
            },
        )
        .await
    }
}

fn cancellation(run: &v1::TaskAttempt, publication: bool) -> Result<&'static str> {
    if publication {
        if !run
            .publication
            .as_ref()
            .is_some_and(|p| matches!(p.state.as_str(), "queued" | "claimed" | "prepared"))
        {
            return Err(Error::blocked(
                "No cancellable publication. Check status and the remote PR.",
            ));
        }
        return Ok("Cancel publication. A branch already pushed to GitHub may remain.");
    }
    if !matches!(run.state.as_str(), "queued" | "claimed" | "reporting") {
        return Err(Error::blocked(
            "No active coding run. To stop a pending publication use cancel --publication.",
        ));
    }
    Ok("Cancel the coding run. Requests already sent to a model may still incur charges.")
}

async fn stop_run(c: &mut Cli, req: v1::CancelTaskExecutionRequest) -> Result<Value> {
    c.begin(CANCEL_RUN, &req)?;
    let receipt = c
        .workflow()
        .cancel_task_execution(req)
        .await?
        .into_inner()
        .receipt
        .ok_or_else(|| Error::invalid("Missing cancellation receipt."))?;
    c.finish(CANCEL_RUN)?;
    Ok(
        json!({"receipt":receipt,"next":"Use watch to verify cleanup and any uncertain provider usage."}),
    )
}

async fn stop_publication(c: &mut Cli, req: v1::CancelTaskPublicationRequest) -> Result<Value> {
    c.begin(CANCEL_PUBLICATION, &req)?;
    let receipt = c
        .workflow()
        .cancel_task_publication(req)
        .await?
        .into_inner()
        .receipt
        .ok_or_else(|| Error::invalid("Missing publication cancellation receipt."))?;
    c.finish(CANCEL_PUBLICATION)?;
    Ok(json!({"receipt":receipt,"next":"Check status and any branch already pushed to GitHub."}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maintainer_destinations_require_signed_delivery() {
        for repository in [
            "https://github.com/AYNI-OSS/ayni.git",
            "https://github.com/ayni-oss/Orchestrator.git",
        ] {
            assert!(requires_signature(repository));
        }
        assert!(!requires_signature(
            "https://github.com/ayni-oss/sandbox.git"
        ));
    }

    #[test]
    fn publication_requires_a_finished_checked_patch_and_never_blindly_retries() {
        let mut run = v1::TaskAttempt {
            state: "completed".into(),
            patch: "diff".into(),
            ..Default::default()
        };
        assert!(effect(&run).is_err());
        run.quality = Some(v1::TaskQualityOutcome {
            state: "passed".into(),
            ..Default::default()
        });
        assert!(effect(&run).is_ok());
        run.publication = Some(v1::TaskPublication {
            state: "uncertain".into(),
            ..Default::default()
        });
        assert!(effect(&run).is_err());
        assert!(cancellation(&run, true).is_err());
        run.publication = Some(v1::TaskPublication {
            state: "queued".into(),
            ..Default::default()
        });
        assert!(cancellation(&run, true).is_ok());
        assert!(cancellation(&run, false).is_err());
    }
}
