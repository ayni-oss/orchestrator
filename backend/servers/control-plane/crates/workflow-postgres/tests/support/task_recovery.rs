use super::{Result, key};
use ayni_orchestrator_workflow_postgres::store::plan_runs::TaskRunFacts;
use ayni_orchestrator_workflow_postgres::store::task_recovery::{
    ProposalInput, RecoveryContent as C, RecoveryInput as I,
};
use ayni_orchestrator_workflow_postgres::{
    StoreError, WorkflowStore, connect, execution::TaskExecutionPreparation, plans::PlanScope,
};

// Both reads must select one and the same attempt at this conversation boundary.
pub async fn snapshot(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    task: &str,
    check: impl Fn(&TaskRunFacts),
) -> std::result::Result<(u64, String), Box<dyn std::error::Error + Send + Sync>> {
    let admitted = store.get_task(scope, task).await?;
    let plan = store.get_plan_run(scope, &admitted.plan_id).await?;
    let page = store
        .project_execution_snapshot(scope.workspace, scope.project, "", 8)
        .await?;
    let project_run = page
        .runs
        .iter()
        .find(|run| run.plan_id == admitted.plan_id)
        .ok_or("missing project run")?;
    for run in [&plan, project_run] {
        assert_eq!(run.conversation_id, scope.conversation);
        assert_eq!(run.approval_id, admitted.approval_id);
        assert_eq!(run.version_id, admitted.version_id);
        assert_eq!(run.revision, plan.revision);
        assert_eq!(run.cursor, plan.cursor);
        let mut rows = run.tasks.iter().filter(|row| row.id == task);
        check(rows.next().ok_or("task missing from execution snapshot")?);
        assert!(
            rows.next().is_none(),
            "multiple attempts projected as current"
        );
    }
    Ok((plan.revision, plan.cursor))
}

pub async fn prove(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    wrong: PlanScope<'_>,
    uncertain: &TaskExecutionPreparation,
    quality: &TaskExecutionPreparation,
    runtime: &str,
) -> Result {
    proposal(store, scope, uncertain, true).await?;
    proposal(store, scope, quality, false).await?;
    let task = &quality.task_id;
    let attempt = &quality.attempt_id;
    assert!(matches!(
        store.list_task_recovery(wrong, task, attempt, "", 20).await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store.list_task_recovery(scope, task, attempt, "", 33).await,
        Err(StoreError::InvalidInput(_))
    ));
    let question = I::Question {
        text: "Should the existing accepted change be retained?".into(),
    };
    assert!(matches!(
        store
            .record_task_recovery(wrong, task, attempt, &key(), &question)
            .await,
        Err(StoreError::NotFound)
    ));
    let command = key();
    let (a, b) = tokio::join!(
        store.record_task_recovery(scope, task, attempt, &command, &question),
        store.record_task_recovery(scope, task, attempt, &command, &question)
    );
    let q = a?;
    assert_eq!(q, b?);
    let waiting = snapshot(store, scope, task, |row| {
        assert_eq!(row.attempt_id, *attempt);
        assert_eq!(row.unanswered_questions, 1);
        assert_eq!(row.recovery_proposals, 1);
    })
    .await?;
    assert!(matches!(
        store
            .record_task_recovery(
                scope,
                task,
                attempt,
                &command,
                &I::Question {
                    text: "changed".into()
                }
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    let answer = I::Answer {
        question_id: q.id.clone(),
        text: "Keep the accepted change; investigate the failed check.".into(),
    };
    let first_key = key();
    let second_key = key();
    let (a, b) = tokio::join!(
        store.record_task_recovery(scope, task, attempt, &first_key, &answer),
        store.record_task_recovery(scope, task, attempt, &second_key, &answer)
    );
    let (record, winner) = match (a, b) {
        (Ok(record), Err(StoreError::TaskExecutionConflict)) => (record, first_key),
        (Err(StoreError::TaskExecutionConflict), Ok(record)) => (record, second_key),
        other => return Err(format!("unexpected answer race: {other:?}").into()),
    };
    let answered = |row: &TaskRunFacts| {
        assert_eq!(row.attempt_id, *attempt);
        assert_eq!(row.unanswered_questions, 0);
        assert_eq!(row.recovery_proposals, 1);
    };
    let resolved = snapshot(store, scope, task, answered).await?;
    assert_eq!(resolved.0, waiting.0 + 1);
    assert_ne!(resolved.1, waiting.1);
    let reopened = WorkflowStore::new(runtime.to_owned());
    assert_eq!(
        reopened
            .record_task_recovery(scope, task, attempt, &winner, &answer)
            .await?,
        record
    );
    assert_eq!(snapshot(&reopened, scope, task, answered).await?, resolved);
    assert!(matches!(
        store
            .record_task_recovery(
                scope,
                task,
                attempt,
                &key(),
                &I::Answer {
                    question_id: attempt.clone(),
                    text: "foreign question".into()
                }
            )
            .await,
        Err(StoreError::NotFound)
    ));
    retention(store, scope, task, attempt, runtime, &q.id).await
}
async fn retention(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    task: &str,
    attempt: &str,
    runtime: &str,
    question_id: &str,
) -> Result {
    let mut records = Vec::new();
    let mut after = String::new();
    loop {
        let page = store
            .list_task_recovery(scope, task, attempt, &after, 1)
            .await?;
        if page.records.iter().any(|r| r.id == question_id) {
            assert_eq!(
                page.question_answers.len(),
                1,
                "answer must survive a question-only page"
            );
            let C::Answer {
                question_id: answered,
                ..
            } = &page.question_answers[0].content
            else {
                return Err("answer projection missing".into());
            };
            assert_eq!(answered, question_id);
        } else {
            assert!(page.question_answers.is_empty());
        }
        records.extend(page.records);
        after = page.next_after_id;
        if after.is_empty() {
            break;
        }
    }
    assert_eq!(records.len(), 3);
    let reopened = WorkflowStore::new(runtime.to_owned());
    assert_eq!(
        records,
        reopened
            .list_task_recovery(scope, task, attempt, "", 32)
            .await?
            .records
    );
    let (db, driver) = connect(runtime).await?;
    assert!(
        db.execute(
            "UPDATE workflow_task_recovery SET content=content WHERE id=$1",
            &[&question_id]
        )
        .await
        .is_err()
    );
    assert!(
        db.execute(
            "DELETE FROM workflow_task_recovery WHERE id=$1",
            &[&question_id]
        )
        .await
        .is_err()
    );
    driver.abort();
    Ok(())
}
async fn proposal(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    task: &TaskExecutionPreparation,
    uncertain: bool,
) -> Result {
    let before = store
        .get_task_run(scope, &task.task_id, &task.attempt_id)
        .await?;
    let feedback = store
        .list_task_feedback(scope.workspace, scope.project, scope.conversation, "", 32)
        .await?
        .feedback
        .into_iter()
        .find(|f| f.attempt_id == task.attempt_id)
        .ok_or("feedback missing")?;
    let mut input = ProposalInput {
        feedback_id: feedback.id,
        explanation: "Inspect retained work before a bounded recovery.".into(),
        action: "continue".into(),
        additional_seconds: 86_400,
        additional_tokens: 1_000_000,
    };
    let command = key();
    let request = I::Proposal(input.clone());
    let record = store
        .record_task_recovery(scope, &task.task_id, &task.attempt_id, &command, &request)
        .await?;
    assert_eq!(
        record,
        store
            .record_task_recovery(scope, &task.task_id, &task.attempt_id, &command, &request)
            .await?
    );
    let C::Proposal(p) = &record.content else {
        return Err("proposal missing".into());
    };
    assert_eq!(p.evidence.provider_uncertain, uncertain);
    snapshot(store, scope, &task.task_id, |row| {
        assert_eq!(row.attempt_id, task.attempt_id);
        assert!(row.parent_attempt_id.is_empty());
        assert_eq!(row.inputs.as_ref(), Some(&task.inputs));
        assert_eq!(row.provider_uncertain, uncertain);
        assert_eq!(row.state, if uncertain { "cancelled" } else { "completed" });
        assert_eq!(row.quality_state, p.evidence.quality_state);
        assert_eq!(row.quality_digest, p.evidence.quality_digest);
        assert_eq!(row.unanswered_questions, 0);
        assert_eq!(row.recovery_proposals, 1);
    })
    .await?;
    assert_eq!(
        p.evidence.patch_available,
        before.outcome.as_ref().is_some_and(|o| !o.patch.is_empty())
    );
    assert_eq!(p.evidence.source_commit, before.command.source_commit);
    if !uncertain {
        assert_eq!(p.evidence.quality_state, "failed");
        assert!(!p.evidence.quality_digest.is_empty());
    }
    input.additional_seconds = 0;
    assert!(matches!(
        store
            .record_task_recovery(
                scope,
                &task.task_id,
                &task.attempt_id,
                &key(),
                &I::Proposal(input.clone())
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    input.additional_seconds = 301;
    assert!(matches!(
        store
            .record_task_recovery(
                scope,
                &task.task_id,
                &task.attempt_id,
                &command,
                &I::Proposal(input)
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    assert_eq!(
        before,
        store
            .get_task_run(scope, &task.task_id, &task.attempt_id)
            .await?
    );
    Ok(())
}
