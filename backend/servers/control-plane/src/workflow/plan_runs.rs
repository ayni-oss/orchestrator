//! Compact, typed observations for generated clients. Transitions and
//! authorization remain in the existing command transactions.
use super::{MAX_RESPONSE_BYTES, RequestContext, StoreError, WorkflowStore, plans, v1};
use ayni_orchestrator_events::task_execution::digest;
use ayni_orchestrator_observability::workflow::{Workflow, finish};
use ayni_orchestrator_workflow_postgres::store::plan_runs::{PlanRun, TaskRunFacts};
use prost::Message as _;
use tonic::{Request, Response, Status};
use tracing::Instrument as _;
use v1::{
    RunStageState as Stage, TaskRunAction as Action, TaskRunBlocker as Blocker, TaskRunSnapshot,
};

pub(super) async fn get(
    store: &WorkflowStore,
    request: Request<v1::GetPlanRunRequest>,
) -> Result<Response<v1::GetPlanRunResponse>, Status> {
    let context = RequestContext::new(&request);
    let r = request.into_inner();
    let span = Workflow {
        workspace_id: r.workspace_id.clone(),
        project_id: r.project_id.clone(),
        conversation_id: r.conversation_id.clone(),
        ..Workflow::default()
    }
    .span("execution.plan.read");
    let result = store
        .get_plan_run(
            plans::scope(&r.workspace_id, &r.project_id, &r.conversation_id),
            &r.plan_id,
        )
        .instrument(span.clone())
        .await;
    finish(&span, result.is_ok());
    let run = result.map_err(|e| context.store(&e))?;
    Ok(context.response(v1::GetPlanRunResponse {
        run: Some(snapshot(run)),
    }))
}

pub(super) async fn project(
    store: &WorkflowStore,
    request: Request<v1::GetProjectExecutionSnapshotRequest>,
) -> Result<Response<v1::GetProjectExecutionSnapshotResponse>, Status> {
    let context = RequestContext::new(&request);
    let r = request.into_inner();
    let span = Workflow {
        workspace_id: r.workspace_id.clone(),
        project_id: r.project_id.clone(),
        ..Workflow::default()
    }
    .span("execution.project.read");
    let result = store
        .project_execution_snapshot(&r.workspace_id, &r.project_id, &r.page_token, r.limit)
        .instrument(span.clone())
        .await;
    finish(&span, result.is_ok());
    let page = result.map_err(|e| context.store(&e))?;
    let response = v1::GetProjectExecutionSnapshotResponse {
        runs: page.runs.into_iter().map(snapshot).collect(),
        next_page_token: page.next_page_token,
    };
    if response.encoded_len() > MAX_RESPONSE_BYTES {
        return Err(context.store(&StoreError::Capacity("execution_snapshot")));
    }
    Ok(context.response(response))
}

fn snapshot(plan: PlanRun) -> v1::PlanRunSnapshot {
    let tasks = plan
        .tasks
        .iter()
        .map(|facts| {
            let mut result = task(facts);
            if facts.state.is_empty()
                && !facts.attempt_id.is_empty()
                && let Some(prep) = &facts.preparation
                && let Some(runtime) = &prep.reviewed_runtime
            {
                result.pending_reviewed_start = Some(v1::StartReviewedTaskRequest {
                    task: Some(v1::GetTaskRequest {
                        workspace_id: plan.workspace_id.clone(),
                        project_id: plan.project_id.clone(),
                        conversation_id: plan.conversation_id.clone(),
                        task_id: facts.id.clone(),
                    }),
                    review: Some(v1::ReviewTaskRunResponse {
                        preflight: None,
                        repository_id: runtime.repository_id.clone(),
                        preparation_id: runtime.preparation_id.clone(),
                        inputs: plans::preparation(prep.clone()).inputs,
                    }),
                    idempotency_key: facts.preparation_key.clone(),
                });
            }
            result
        })
        .collect();
    v1::PlanRunSnapshot {
        workspace_id: plan.workspace_id,
        project_id: plan.project_id,
        conversation_id: plan.conversation_id,
        plan_id: plan.plan_id,
        version_id: plan.version_id,
        approval_id: plan.approval_id,
        title: plan.title,
        conversation_revision: plan.revision,
        resume_cursor: plan.cursor,
        tasks,
    }
}

fn task(facts: &TaskRunFacts) -> TaskRunSnapshot {
    let mut result = TaskRunSnapshot {
        task_id: facts.id.clone(),
        deadline_unix_seconds: facts.deadline,
        task_key: facts.key.clone(),
        attempt_id: facts.attempt_id.clone(),
        parent_attempt_id: facts.parent_attempt_id.clone(),
        execution: Stage::Waiting.into(),
        quality: Stage::Unobserved.into(),
        acceptance: Stage::Unobserved.into(),
        cleanup: Stage::Unobserved.into(),
        publication: Stage::Unobserved.into(),
        quality_digest: facts.quality_digest.clone(),
        publication_id: facts.publication_id.clone(),
        unanswered_questions: facts.unanswered_questions,
        recovery_proposals: facts.recovery_proposals,
        ..Default::default()
    };
    if let Some(limits) = facts.allowance {
        result.max_seconds = limits.max_seconds;
        result.max_tokens = limits.max_tokens;
    }
    if let Some(inputs) = &facts.inputs {
        result.max_seconds = inputs.max_seconds;
        result.max_tokens = inputs.max_tokens;
        result.upstream_selections = inputs
            .upstream_selections
            .iter()
            .map(|s| v1::TaskUpstreamSelection {
                task_id: s.task_id.clone(),
                attempt_id: s.attempt_id.clone(),
                commit_sha: s.commit_sha.clone(),
            })
            .collect();
    }
    if facts.unanswered_questions > 0 {
        result.actions.push(Action::AnswerQuestion.into());
        result.blockers.push(Blocker::Question.into());
    }
    if facts.state.is_empty() {
        preparation(facts, &mut result);
    } else {
        execution(facts, &mut result);
        publication(facts, &mut result);
    }
    result
}

fn preparation(facts: &TaskRunFacts, result: &mut TaskRunSnapshot) {
    if !facts.attempt_id.is_empty() {
        let action = if facts
            .preparation
            .as_ref()
            .is_some_and(|p| p.reviewed_runtime.is_some())
        {
            Action::ResumeReviewedStart
        } else {
            Action::StartPrepared
        };
        result.actions.push(action.into());
        return;
    }
    if facts.dependencies.is_empty() {
        result.actions.push(Action::ReviewRun.into());
    } else {
        result.actions.push(Action::PrepareInputs.into());
    }
    let Some(prep) = &facts.preparation else {
        if !facts.dependencies.is_empty() {
            result.blockers.push(Blocker::Upstream.into());
        }
        return;
    };
    result.execution = Stage::Blocked.into();
    let inputs = &prep.inputs;
    let missing_source = inputs.repository.is_empty()
        || inputs.source_ref.is_empty()
        || inputs.source_commit.is_empty();
    for (missing, reason) in [
        (missing_source, Blocker::Source),
        (inputs.lock_digest.is_empty(), Blocker::Lock),
        (inputs.runtime_image.is_empty(), Blocker::Runtime),
        (
            inputs.max_seconds == 0 || inputs.max_tokens == 0,
            Blocker::Allowance,
        ),
        (
            inputs.upstream_selections.len() < facts.dependencies.len(),
            Blocker::Upstream,
        ),
        (
            prep.configuration_revision_id.is_empty(),
            Blocker::Configuration,
        ),
    ] {
        if missing {
            result.blockers.push(reason.into());
        }
    }
    if result.blockers.is_empty() {
        result.blockers.push(Blocker::Preparation.into());
    }
}

fn execution(facts: &TaskRunFacts, result: &mut TaskRunSnapshot) {
    let state = facts.state.as_str();
    let active = matches!(state, "queued" | "claimed" | "reporting");
    if active {
        result.actions.push(Action::CancelRun.into());
    }
    result.cleanup = match state {
        "queued" | "claimed" => Stage::Waiting,
        "reporting" | "cancelling" => Stage::Running,
        _ => Stage::Succeeded,
    }
    .into();
    let coding = facts.outcome.as_ref();
    result.tokens_used = coding.and_then(|o| o.total_tokens);
    if let Some(outcome) = coding.filter(|o| !o.patch.is_empty()) {
        result.patch_digest = digest(outcome.patch.as_bytes());
    }
    // A retained patch still belongs to the attempt if stop was requested
    // between coding and cleanup. That attempt cannot be published.
    let lifecycle = if matches!(state, "cancelling" | "cancelled") {
        state
    } else {
        coding.map_or(state, |o| o.state.as_str())
    };
    result.execution = match lifecycle {
        "queued" => Stage::Queued,
        "claimed" => Stage::Running,
        "completed" => Stage::Succeeded,
        "failed" => Stage::Failed,
        "interrupted" => Stage::Interrupted,
        "cancelling" => Stage::Cancelling,
        "cancelled" => Stage::Cancelled,
        "uncertain" => Stage::Uncertain,
        _ => Stage::Unobserved,
    }
    .into();
    result.quality = match facts.quality_state.as_str() {
        "passed" => Stage::Succeeded,
        "failed" => Stage::Failed,
        "blocked" => Stage::Blocked,
        "interrupted" => Stage::Interrupted,
        _ if state == "reporting" && result.execution() == Stage::Succeeded => Stage::Running,
        _ => Stage::Unobserved,
    }
    .into();
    result.acceptance = acceptance(facts).into();
    recovery(facts, result);
}

fn acceptance(facts: &TaskRunFacts) -> Stage {
    let Some(ev) = &facts.acceptance else {
        return Stage::Unobserved;
    };
    if ev.quality.is_empty() || ev.quality != facts.quality_digest || ev.checks.is_empty() {
        return Stage::Blocked;
    }
    if ev.checks.iter().any(|r| r.state == "failed") || ev.decisions.iter().any(|d| !d.approved) {
        return Stage::Failed;
    }
    if facts.quality_state != "passed"
        || facts.state != "completed"
        || ev.checks.iter().any(|r| r.state != "passed")
    {
        return Stage::Blocked;
    }
    if !ev.pending.is_empty() {
        return Stage::Waiting;
    }
    if ev.accepted && !ev.acceptance.is_empty() {
        Stage::Succeeded
    } else {
        Stage::Blocked
    }
}

fn recovery(facts: &TaskRunFacts, result: &mut TaskRunSnapshot) {
    let state = facts.state.as_str();
    if facts.provider_uncertain || result.execution() == Stage::Uncertain {
        result.blockers.push(Blocker::ProviderUncertain.into());
        result.actions.push(Action::ReconcileProvider.into());
    }
    if matches!(result.execution(), Stage::Failed | Stage::Interrupted) {
        result.blockers.push(Blocker::Execution.into());
    }
    if matches!(
        result.quality(),
        Stage::Failed | Stage::Blocked | Stage::Interrupted
    ) {
        result.blockers.push(Blocker::Quality.into());
    }
    if result.cleanup() == Stage::Succeeded
        && !facts.provider_uncertain
        && facts.has_feedback
        && facts.publication_state.is_empty()
        && matches!(state, "failed" | "interrupted" | "completed" | "cancelled")
        && (state != "completed"
            || result.quality() != Stage::Succeeded
            || result.acceptance() == Stage::Failed)
    {
        result.actions.push(Action::ReviewRecovery.into());
    }
}

fn publication(facts: &TaskRunFacts, result: &mut TaskRunSnapshot) {
    result.commit_sha.clone_from(&facts.commit_sha);
    if let Some(pr) = &facts.publication {
        result.pr_url.clone_from(&pr.pr_url);
    }
    let state = facts.publication_state.as_str();
    result.publication = match state {
        "queued" | "claimed" | "prepared" => {
            result.actions.push(Action::CancelPublication.into());
            if state == "queued" {
                Stage::Queued
            } else {
                Stage::Running
            }
        }
        "creating" => Stage::Running,
        "draft" => {
            result.actions.push(Action::InspectPullRequest.into());
            Stage::Succeeded
        }
        "uncertain" => {
            result.blockers.push(Blocker::Publication.into());
            Stage::Uncertain
        }
        "blocked" => {
            result.blockers.push(Blocker::Publication.into());
            if facts.can_recheck_publication {
                result.actions.push(Action::ReconcilePublication.into());
            }
            Stage::Blocked
        }
        "cancelled" => Stage::Cancelled,
        _ if facts.state == "completed" && result.quality() == Stage::Succeeded => {
            if result.patch_digest.is_empty() {
                result.blockers.push(Blocker::EmptyPatch.into());
                result.actions.push(Action::RevisePlan.into());
                Stage::Blocked
            } else if result.acceptance() != Stage::Succeeded {
                result.blockers.push(Blocker::Publication.into());
                Stage::Blocked
            } else {
                result.actions.push(Action::ReviewPublication.into());
                Stage::Waiting
            }
        }
        _ => Stage::Unobserved,
    }
    .into();
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::task_execution::TaskOutcome;

    #[test]
    fn only_a_current_explicit_acceptance_receipt_offers_publication() {
        use ayni_orchestrator_events::task_execution::ProbeResult;
        use ayni_orchestrator_workflow_postgres::store::engineering::Evidence;
        let mut facts = TaskRunFacts {
            state: "completed".into(),
            outcome: Some(TaskOutcome {
                state: "completed".into(),
                patch: "diff".into(),
                ..Default::default()
            }),
            quality_state: "passed".into(),
            quality_digest: digest(b"quality"),
            ..Default::default()
        };
        assert_eq!(task(&facts).publication(), Stage::Blocked);
        assert!(task(&facts).actions.is_empty());
        facts.acceptance = Some(Evidence {
            candidate: digest(b"candidate"),
            quality: facts.quality_digest.clone(),
            checks: vec![ProbeResult {
                state: "failed".into(),
                ..Default::default()
            }],
            decisions: vec![],
            pending: vec!["name".into()],
            accepted: false,
            acceptance: String::new(),
        });
        assert_eq!(task(&facts).acceptance(), Stage::Failed);
        if let Some(ev) = &mut facts.acceptance {
            ev.checks[0].state = "passed".into();
        }
        assert_eq!(task(&facts).acceptance(), Stage::Waiting);
        assert_eq!(task(&facts).publication(), Stage::Blocked);
        if let Some(ev) = &mut facts.acceptance {
            ev.pending.clear();
            ev.accepted = true;
            ev.acceptance = digest(b"receipt");
        }
        let accepted = task(&facts);
        assert_eq!(accepted.acceptance(), Stage::Succeeded);
        assert_eq!(accepted.publication(), Stage::Waiting);
        assert_eq!(accepted.actions, [Action::ReviewPublication as i32]);
        facts.quality_digest = digest(b"another");
        assert_eq!(task(&facts).acceptance(), Stage::Blocked);
        assert!(task(&facts).actions.is_empty());
    }

    #[test]
    fn cancellation_preserves_evidence_without_offering_publication() {
        let mut facts = TaskRunFacts {
            state: "cancelling".into(),
            outcome: Some(TaskOutcome {
                state: "completed".into(),
                patch: "diff".into(),
                ..Default::default()
            }),
            quality_state: "passed".into(),
            ..Default::default()
        };
        let stopping = task(&facts);
        assert_eq!(stopping.execution(), Stage::Cancelling);
        assert_eq!(stopping.cleanup(), Stage::Running);
        assert!(stopping.actions.is_empty());
        facts.state = "cancelled".into();
        let stopped = task(&facts);
        assert_eq!(stopped.execution(), Stage::Cancelled);
        assert_eq!(stopped.quality(), Stage::Succeeded);
        assert_eq!(stopped.cleanup(), Stage::Succeeded);
        assert_eq!(stopped.patch_digest, digest(b"diff"));
        assert!(stopped.actions.is_empty());
        // A deadline stop has independently retained feedback to review.
        facts.has_feedback = true;
        assert_eq!(task(&facts).actions, [Action::ReviewRecovery as i32]);
    }

    #[test]
    fn uncertain_create_waits_for_readback_and_only_a_revision_conflict_can_request_recheck() {
        let mut facts = TaskRunFacts {
            state: "completed".into(),
            publication_state: "uncertain".into(),
            ..Default::default()
        };
        assert_eq!(task(&facts).publication(), Stage::Uncertain);
        assert!(task(&facts).actions.is_empty());
        facts.publication_state = "blocked".into();
        assert!(task(&facts).actions.is_empty());
        facts.can_recheck_publication = true;
        assert_eq!(task(&facts).actions, [Action::ReconcilePublication as i32]);
    }
}
