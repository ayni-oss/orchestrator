use super::{RequestContext, WorkflowStore, plans, v1};
use ayni_orchestrator_observability::workflow::{Workflow, finish, identity_context};
use ayni_orchestrator_workflow_postgres::store::engineering::Decision;
use ayni_orchestrator_workflow_postgres::store::task_runs::{RunReceipt, TaskAttemptSnapshot};
use tonic::{Request, Response, Status};
use tracing::Instrument as _;

pub(super) async fn candidate(
    store: &WorkflowStore,
    request: Request<v1::GetCandidateEvidenceRequest>,
) -> Result<Response<v1::GetCandidateEvidenceResponse>, Status> {
    let context = RequestContext::new(&request);
    let a = request
        .into_inner()
        .attempt
        .ok_or_else(|| Status::invalid_argument("attempt"))?;
    let scope = plans::scope(&a.workspace_id, &a.project_id, &a.conversation_id);
    let ev = store
        .candidate_evidence(scope, &a.task_id, &a.attempt_id)
        .await
        .map_err(|e| context.store(&e))?;
    Ok(context.response(v1::GetCandidateEvidenceResponse {
        candidate_digest: ev.candidate,
        quality_digest: ev.quality,
        checks: ev
            .checks
            .into_iter()
            .map(|r| v1::IndependentCheckResult {
                id: r.id,
                state: r.state,
                exit_code: r.exit_code,
                stdout_digest: r.stdout_digest,
            })
            .collect(),
        decisions: ev
            .decisions
            .into_iter()
            .map(|d| v1::CandidateDecision {
                id: d.id,
                approved: d.approved,
                reason: d.reason,
            })
            .collect(),
        pending_judgments: ev.pending,
        accepted: ev.accepted,
        acceptance_digest: ev.acceptance,
    }))
}

pub(super) async fn decide(
    store: &WorkflowStore,
    request: Request<v1::RecordCandidateDecisionRequest>,
) -> Result<Response<v1::RecordCandidateDecisionResponse>, Status> {
    let context = RequestContext::new(&request);
    let v = request.into_inner();
    let a = v
        .attempt
        .ok_or_else(|| Status::invalid_argument("attempt"))?;
    let scope = plans::scope(&a.workspace_id, &a.project_id, &a.conversation_id);
    let d = v
        .decision
        .as_ref()
        .ok_or_else(|| Status::invalid_argument("decision"))?;
    let input = Decision {
        digest: &v.candidate_digest,
        id: &d.id,
        approved: d.approved,
        reason: &d.reason,
        key: &v.idempotency_key,
    };
    store
        .decide_candidate(scope, &a.task_id, &a.attempt_id, input)
        .await
        .map_err(|e| context.store(&e))?;
    Ok(context.response(v1::RecordCandidateDecisionResponse {
        candidate_digest: v.candidate_digest,
        decision: v.decision,
    }))
}

pub(super) async fn steps(
    store: &WorkflowStore,
    request: Request<v1::ListTaskStepsRequest>,
) -> Result<Response<v1::ListTaskStepsResponse>, Status> {
    let context = RequestContext::new(&request);
    let v = request.into_inner();
    let a = v
        .attempt
        .ok_or_else(|| Status::invalid_argument("attempt"))?;
    let scope = plans::scope(&a.workspace_id, &a.project_id, &a.conversation_id);
    let (page, next) = store
        .task_steps(scope, &a.task_id, &a.attempt_id, v.after_sequence, v.limit)
        .await
        .map_err(|e| context.store(&e))?;
    Ok(context.response(v1::ListTaskStepsResponse {
        steps: page
            .into_iter()
            .map(|s| v1::TaskStep {
                sequence: s.sequence,
                kind: s.kind,
                name: s.name,
                state: s.state,
                digest: s.digest,
                total_tokens: s.total_tokens,
                input_tokens: s.input_tokens,
                output_tokens: s.output_tokens,
                available_tokens: s.available_tokens,
                available_seconds: s.available_seconds,
                parent_attempt_id: s.parent_attempt_id,
            })
            .collect(),
        next_after_sequence: next,
    }))
}
pub(super) async fn start(
    store: &WorkflowStore,
    request: Request<v1::StartTaskExecutionRequest>,
) -> Result<Response<v1::StartTaskExecutionResponse>, Status> {
    let context = RequestContext::new(&request);
    let v = request.into_inner();
    let span = Workflow {
        workspace_id: v.workspace_id.clone(),
        project_id: v.project_id.clone(),
        conversation_id: v.conversation_id.clone(),
        task_id: v.task_id.clone(),
        attempt_id: v.attempt_id.clone(),
        ..Workflow::default()
    }
    .span_with_context(
        "task.api.start",
        identity_context(&v.attempt_id).as_ref(),
        false,
    );
    let result = store
        .start_task_execution(
            plans::scope(&v.workspace_id, &v.project_id, &v.conversation_id),
            &v.task_id,
            &v.attempt_id,
            &v.idempotency_key,
            &v.source_pack,
        )
        .instrument(span.clone())
        .await;
    finish(&span, result.is_ok());
    let result = result.map_err(|e| context.store(&e))?;
    Ok(context.response(v1::StartTaskExecutionResponse {
        receipt: Some(receipt(result)),
    }))
}
pub(super) async fn cancel(
    store: &WorkflowStore,
    request: Request<v1::CancelTaskExecutionRequest>,
) -> Result<Response<v1::CancelTaskExecutionResponse>, Status> {
    let context = RequestContext::new(&request);
    let v = request.into_inner();
    let result = store
        .cancel_task_execution(
            plans::scope(&v.workspace_id, &v.project_id, &v.conversation_id),
            &v.task_id,
            &v.attempt_id,
            &v.idempotency_key,
        )
        .await
        .map_err(|e| context.store(&e))?;
    Ok(context.response(v1::CancelTaskExecutionResponse {
        receipt: Some(receipt(result)),
    }))
}
pub(super) async fn get(
    store: &WorkflowStore,
    request: Request<v1::GetTaskAttemptRequest>,
) -> Result<Response<v1::GetTaskAttemptResponse>, Status> {
    let context = RequestContext::new(&request);
    let v = request.into_inner();
    let TaskAttemptSnapshot {
        run,
        publication,
        timing,
    } = store
        .get_task_attempt(
            plans::scope(&v.workspace_id, &v.project_id, &v.conversation_id),
            &v.task_id,
            &v.attempt_id,
        )
        .await
        .map_err(|e| context.store(&e))?;
    let quality_digest = run
        .quality
        .as_ref()
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|_| Status::internal("quality evidence unavailable"))?
        .map(|b| ayni_orchestrator_events::task_execution::digest(&b))
        .unwrap_or_default();
    let outcome = run.outcome.unwrap_or_default();
    let hash = ayni_orchestrator_events::task_execution::digest(outcome.patch.as_bytes());
    Ok(context.response(v1::GetTaskAttemptResponse {
        attempt: Some(v1::TaskAttempt {
            revision_target: run
                .command
                .revision_target
                .map(|target| v1::TaskRevisionTarget {
                    publication_id: target.publication_id,
                    base_branch: target.base_branch,
                    pr_number: target.pr_number,
                }),
            timing: Some(timing_projection(&timing)),
            max_seconds: run.command.max_seconds,
            max_tokens: run.command.max_tokens,
            saved_input_patch: run
                .command
                .recovery
                .as_ref()
                .map(|c| c.seed_patch.clone())
                .unwrap_or_default(),
            parent_attempt_id: run
                .command
                .recovery
                .as_ref()
                .map(|c| c.parent_attempt_id.clone())
                .unwrap_or_default(),
            recovery_proposal_id: run
                .command
                .recovery
                .as_ref()
                .map(|c| c.proposal_id.clone())
                .unwrap_or_default(),
            execution_outcome: outcome.state,
            quality_digest,
            publication: publication.map(super::publications::projection),
            quality: run.quality.map(quality_projection),
            attempt_id: run.command.attempt_id,
            task_id: run.command.task_id,
            state: run.state,
            generation: run.generation,
            pod_uid: run.pod_uid,
            provider_state: run.provider_state,
            patch: outcome.patch,
            safe_reason: outcome.safe_reason,
            patch_digest: hash,
            source_commit: run.command.source_commit,
            runtime_image: run.command.runtime_image,
            configuration_revision_id: run.command.configuration_revision_id,
        }),
    }))
}
fn quality_projection(
    q: ayni_orchestrator_events::task_quality::QualityOutcome,
) -> v1::TaskQualityOutcome {
    v1::TaskQualityOutcome {
        state: q.state,
        safe_reason: q.safe_reason,
        snapshot_digest: q.snapshot_digest,
        lock_digest: q.lock_digest,
        runtime_image: q.runtime_image,
        runtime_platform: q.runtime_platform,
        runtime_metadata_digest: q.runtime_metadata_digest,
        executor_digest: q.executor_digest,
        exit_code: q.exit_code,
        artifact_digest: q.artifact_digest,
        artifact: q.artifact,
        expected_targets: q.expected_targets,
        completed_targets: q.completed_targets,
        contract_digest: q.contract_digest,
        lock_fingerprint: q.lock_fingerprint,
        source_fingerprint: q.source_fingerprint,
        validation_input_digest: q.validation_input_digest,
    }
}
fn receipt(r: RunReceipt) -> v1::TaskExecutionCommandReceipt {
    v1::TaskExecutionCommandReceipt {
        command_id: r.command_id,
        attempt_id: r.attempt_id,
        conversation_revision: r.conversation_revision,
        resume_cursor: r.resume_cursor,
    }
}

pub(super) async fn feedback(
    store: &WorkflowStore,
    request: Request<v1::ListTaskFeedbackRequest>,
) -> Result<Response<v1::ListTaskFeedbackResponse>, Status> {
    let context = RequestContext::new(&request);
    let value = request.into_inner();
    let page = store
        .list_task_feedback(
            &value.workspace_id,
            &value.project_id,
            &value.conversation_id,
            &value.after_id,
            value.limit,
        )
        .await
        .map_err(|e| context.store(&e))?;
    Ok(context.response(v1::ListTaskFeedbackResponse {
        feedback: page
            .feedback
            .into_iter()
            .map(|v| v1::TaskFeedback {
                id: v.id,
                workspace_id: v.workspace_id,
                project_id: v.project_id,
                conversation_id: v.conversation_id,
                task_id: v.task_id,
                attempt_id: v.attempt_id,
                category: v.category,
                state: if v.recovery_attempt_id.is_empty() {
                    "open"
                } else {
                    "resolved"
                }
                .into(),
                recovery_attempt_id: v.recovery_attempt_id,
                recovery_state: v.recovery_state,
                recovery_quality_state: v.recovery_quality_state,
                safe_reason: v.safe_reason,
                summary: v.summary,
                created_at: Some(super::timestamp(v.created_at)),
            })
            .collect(),
        next_after_id: page.next_after_id,
    }))
}

fn timing_projection(
    timing: &ayni_orchestrator_workflow_postgres::store::task_timing::TaskTiming,
) -> v1::TaskExecutionTiming {
    v1::TaskExecutionTiming {
        queue_accepted_at: timing.queue_accepted_at.map(super::timestamp),
        claim_accepted_at: timing.claim_accepted_at.map(super::timestamp),
        coding_result_accepted_at: timing.coding_result_accepted_at.map(super::timestamp),
        quality_result_accepted_at: timing.quality_result_accepted_at.map(super::timestamp),
        execution_stopped_at: timing.execution_stopped_at.map(super::timestamp),
        publication_authorized_at: timing.publication_authorized_at.map(super::timestamp),
        publication_claim_accepted_at: timing.publication_claim_accepted_at.map(super::timestamp),
        publication_result_accepted_at: timing.publication_result_accepted_at.map(super::timestamp),
        observed_at: timing.observed_at.map(super::timestamp),
    }
}
