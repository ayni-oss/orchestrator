//! Feedback, scope and retention across execution failures and cleanup.
use super::{PlanScope, Result, StoreError, WorkflowStore, connect, key, recovery};

pub async fn prove(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    wrong: PlanScope<'_>,
    runtime: &str,
) -> Result {
    let page = store
        .list_task_feedback(scope.workspace, scope.project, scope.conversation, "", 32)
        .await?;
    assert_eq!(
        page.feedback.len(),
        7,
        "execution and quality attention survive each accepted failure boundary"
    );
    let expired = page
        .feedback
        .iter()
        .find(|f| f.safe_reason == "execution_deadline_exceeded")
        .ok_or("deadline feedback missing")?;
    recovery::snapshot(store, scope, &expired.task_id, |facts| {
        assert_eq!(facts.state, "cancelled");
        assert!(facts.has_feedback);
    })
    .await?;
    let mut reasons: Vec<_> = page
        .feedback
        .iter()
        .map(|v| v.safe_reason.as_str())
        .collect();
    reasons.sort_unstable();
    assert_eq!(
        reasons,
        vec![
            "execution_deadline_exceeded",
            "execution_failed",
            "execution_interrupted",
            "provider_uncertain",
            "quality_blocked",
            "quality_failed",
            "quality_interrupted"
        ]
    );
    assert!(
        page.feedback
            .iter()
            .all(|v| v.conversation_id == scope.conversation && !v.summary.is_empty())
    );
    assert_eq!(
        page,
        store
            .list_task_feedback(scope.workspace, scope.project, "", "", 32)
            .await?
    );
    assert!(
        store
            .list_task_feedback(wrong.workspace, wrong.project, wrong.conversation, "", 32)
            .await?
            .feedback
            .is_empty()
    );
    let reopened = WorkflowStore::new(runtime.to_owned());
    assert_eq!(
        page,
        reopened
            .list_task_feedback(scope.workspace, scope.project, scope.conversation, "", 32)
            .await?
    );
    let mut ids = Vec::new();
    let mut after = String::new();
    loop {
        let part = store
            .list_task_feedback(scope.workspace, scope.project, "", &after, 1)
            .await?;
        ids.extend(part.feedback.into_iter().map(|v| v.id));
        if part.next_after_id.is_empty() {
            break;
        }
        after = part.next_after_id;
    }
    assert_eq!(
        ids,
        page.feedback
            .iter()
            .map(|v| v.id.clone())
            .collect::<Vec<_>>()
    );
    prove_feedback_read_bounds(store, scope).await?;
    let (db, driver) = connect(runtime).await?;
    assert!(
        db.execute(
            "UPDATE workflow_task_feedback SET safe_reason='execution_failed' WHERE id=$1",
            &[&ids[0]]
        )
        .await
        .is_err()
    );
    assert!(
        db.execute("DELETE FROM workflow_task_feedback WHERE id=$1", &[&ids[0]])
            .await
            .is_err()
    );
    driver.abort();
    Ok(())
}

async fn prove_feedback_read_bounds(store: &WorkflowStore, scope: PlanScope<'_>) -> Result {
    assert!(matches!(
        store
            .list_task_feedback(scope.workspace, scope.project, "", "", 33)
            .await,
        Err(StoreError::InvalidInput("limit"))
    ));
    assert!(matches!(
        store
            .list_task_feedback(scope.workspace, scope.project, "", "invalid", 20)
            .await,
        Err(StoreError::InvalidInput("after_id"))
    ));
    assert!(matches!(
        store
            .list_task_feedback(scope.workspace, &key(), "", "", 20)
            .await,
        Err(StoreError::NotFound)
    ));
    let other_workspace = store
        .create_workspace(&key(), "Other workspace")
        .await?
        .resource;
    assert!(matches!(
        store
            .list_task_feedback(&other_workspace.id, scope.project, "", "", 20)
            .await,
        Err(StoreError::NotFound)
    ));
    let another = store
        .create_project(&key(), scope.workspace, "Other project", "Isolation")
        .await?
        .resource;
    assert!(matches!(
        store
            .list_task_feedback(scope.workspace, &another.id, scope.conversation, "", 20)
            .await,
        Err(StoreError::NotFound)
    ));
    Ok(())
}
