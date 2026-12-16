//! The observer exercises only generated RPCs. Worker callbacks stay in the
//! separate fixture so losing every local projection is safe.
use super::{Client, TestResult, key, v1};
use prost::Message as _;
use tonic::Code;
use v1::{RunStageState as Stage, TaskRunAction as Action};

#[derive(prost::Message)]
struct RpcStatus {
    #[prost(message, repeated, tag = "3")]
    details: Vec<prost_types::Any>,
}

fn hint(status: &tonic::Status) -> TestResult<v1::RecoveryHint> {
    let details = RpcStatus::decode(status.details())?.details;
    let message = details.first().ok_or("missing error details")?;
    assert_eq!(
        message.type_url,
        "type.googleapis.com/ayni.orchestrator.v1.ErrorDetail"
    );
    Ok(v1::ErrorDetail::decode(message.value.as_slice())?.recovery_hint())
}

fn request(scope: &v1::GetTaskAttemptRequest, plan: &str) -> v1::GetPlanRunRequest {
    v1::GetPlanRunRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        plan_id: plan.into(),
    }
}

pub(super) async fn read(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    plan: &str,
) -> TestResult<v1::PlanRunSnapshot> {
    let run = client
        .get_plan_run(request(scope, plan))
        .await?
        .into_inner()
        .run
        .ok_or("plan missing")?;
    assert_eq!(run.conversation_id, scope.conversation_id);
    assert_eq!(run.plan_id, plan);
    assert!(!run.resume_cursor.is_empty());
    assert_eq!(run.tasks.len(), 1);
    assert_eq!(run.tasks[0].task_id, scope.task_id);
    assert_eq!(run.tasks[0].attempt_id, scope.attempt_id);
    Ok(run)
}

pub(super) async fn queued(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    plan: &str,
) -> TestResult {
    let run = read(client, scope, plan).await?;
    let task = &run.tasks[0];
    assert_eq!(task.execution(), Stage::Queued);
    assert_eq!(task.tokens_used, None);
    assert_eq!((task.max_seconds, task.max_tokens), (600, 10_000));
    assert_eq!(task.actions, [Action::CancelRun as i32]);
    assert!(task.blockers.is_empty());
    let mut foreign = request(scope, plan);
    foreign.project_id = key();
    let error = client
        .get_plan_run(foreign)
        .await
        .err()
        .ok_or("foreign project readable")?;
    assert_eq!(error.code(), Code::NotFound);
    Ok(())
}

pub(super) async fn completed(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    plan: &str,
) -> TestResult {
    let run = read(client, scope, plan).await?;
    let task = &run.tasks[0];
    assert_eq!(task.execution(), Stage::Succeeded);
    assert_eq!(task.quality(), Stage::Succeeded);
    assert_eq!(task.acceptance(), Stage::Unobserved);
    assert_eq!(task.cleanup(), Stage::Succeeded);
    assert_eq!(task.publication(), Stage::Waiting);
    assert_eq!(task.actions, [Action::ReviewPublication as i32]);
    let attempt = client
        .get_task_attempt(scope.clone())
        .await?
        .into_inner()
        .attempt
        .ok_or("attempt missing")?;
    assert_eq!(task.quality_digest, attempt.quality_digest);
    assert_eq!(task.patch_digest, attempt.patch_digest);
    Ok(())
}

pub(super) async fn pages(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    plan: &str,
) -> TestResult {
    let mut input = v1::GetProjectExecutionSnapshotRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        limit: 1,
        ..Default::default()
    };
    let first = client
        .get_project_execution_snapshot(input.clone())
        .await?
        .into_inner();
    assert_eq!(first.runs.len(), 1);
    assert!(!first.next_page_token.is_empty());
    input.page_token = first.next_page_token;
    let second = client
        .get_project_execution_snapshot(input.clone())
        .await?
        .into_inner();
    assert_eq!(second.runs.len(), 1);
    assert!(second.next_page_token.is_empty());
    assert_ne!(first.runs[0].plan_id, second.runs[0].plan_id);
    let queued = read(client, scope, plan).await?;
    assert!(first.runs.contains(&queued) || second.runs.contains(&queued));
    let published = [&first.runs[0], &second.runs[0]]
        .into_iter()
        .find(|r| r.plan_id != plan)
        .ok_or("first delivery missing")?;
    assert_eq!(published.tasks[0].publication(), Stage::Succeeded);
    assert_eq!(published.tasks[0].pr_url, super::PR_URL);
    let question = v1::RecordTaskRecoveryRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        task_id: scope.task_id.clone(),
        attempt_id: scope.attempt_id.clone(),
        idempotency_key: key(),
        content: Some(v1::record_task_recovery_request::Content::Question(
            v1::TaskQuestion {
                text: "Which example should be clarified?".into(),
            },
        )),
    };
    let receipt = client
        .record_task_recovery(question.clone())
        .await?
        .into_inner();
    assert_eq!(
        client
            .record_task_recovery(question.clone())
            .await?
            .into_inner(),
        receipt
    );
    let mut changed = question.clone();
    changed.content = Some(v1::record_task_recovery_request::Content::Question(
        v1::TaskQuestion {
            text: "A different question".into(),
        },
    ));
    let error = client
        .record_task_recovery(changed)
        .await
        .err()
        .ok_or("changed retry accepted")?;
    assert_eq!(error.code(), Code::AlreadyExists);
    assert_eq!(hint(&error)?, v1::RecoveryHint::InspectReceipt);
    let waiting = read(client, scope, plan).await?;
    assert_eq!(
        waiting.conversation_revision,
        queued.conversation_revision + 1
    );
    assert_eq!(waiting.tasks[0].unanswered_questions, 1);
    missed_decision(client, scope, &queued, &waiting).await?;
    let expired = client
        .get_project_execution_snapshot(input)
        .await
        .err()
        .ok_or("mixed pages")?;
    assert_eq!(expired.code(), Code::FailedPrecondition);
    assert_eq!(hint(&expired)?, v1::RecoveryHint::RefreshSnapshot);
    client
        .record_task_recovery(v1::RecordTaskRecoveryRequest {
            idempotency_key: key(),
            content: Some(v1::record_task_recovery_request::Content::Answer(
                v1::TaskAnswer {
                    question_id: receipt.record.ok_or("question missing")?.id,
                    text: "The README example.".into(),
                },
            )),
            ..question
        })
        .await?;
    let answered = read(client, scope, plan).await?;
    assert_eq!(answered.tasks[0].unanswered_questions, 0);
    assert_ne!(waiting.resume_cursor, answered.resume_cursor);
    Ok(())
}

async fn missed_decision(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    before: &v1::PlanRunSnapshot,
    after: &v1::PlanRunSnapshot,
) -> TestResult {
    let mut stream = client
        .watch_conversation(v1::WatchConversationRequest {
            workspace_id: scope.workspace_id.clone(),
            project_id: scope.project_id.clone(),
            conversation_id: scope.conversation_id.clone(),
            after_cursor: Some(before.resume_cursor.clone()),
        })
        .await?
        .into_inner();
    let message = tokio::time::timeout(std::time::Duration::from_secs(8), stream.message())
        .await??
        .ok_or("watch ended")?;
    let Some(v1::watch_conversation_response::Frame::Update(update)) = message.frame else {
        return Err("missing replay of decision".into());
    };
    assert_eq!(update.conversation_revision, after.conversation_revision);
    assert_eq!(update.cursor, after.resume_cursor);
    assert!(update.affected_resource_ids.contains(&scope.attempt_id));
    let history = client
        .list_execution_timeline(v1::ListExecutionTimelineRequest {
            workspace_id: scope.workspace_id.clone(),
            project_id: scope.project_id.clone(),
            conversation_id: scope.conversation_id.clone(),
            limit: 1,
            ..Default::default()
        })
        .await?
        .into_inner();
    assert_eq!(history.snapshot_revision, after.conversation_revision);
    let entry = history.entries.first().ok_or("timeline empty")?;
    let activity = entry.activity.as_ref().ok_or("missing activity")?;
    assert_eq!(activity.id, update.activity_id);
    assert_eq!(activity.conversation_revision, update.conversation_revision);
    assert_eq!(entry.affected_resource_ids, update.affected_resource_ids);
    Ok(())
}
