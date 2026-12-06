use super::{Error, Fixture, Operation, TestResult, key};
use ayni_orchestrator_workflow_postgres::{
    StoreError, WorkflowStore, connect,
    execution::{ExecutionInputs, ReviewedRuntime, ReviewedTaskReceipt, TaskExecutionPreparation},
    plans::{PlanContent, PlanScope, PlanTaskSpecification},
    store::task_runs::RunReceipt,
};

struct Review<'a> {
    store: &'a WorkflowStore,
    scope: PlanScope<'a>,
    inputs: ExecutionInputs,
    runtime: ReviewedRuntime,
}

impl Review<'_> {
    async fn prepare(
        &self,
        task: &str,
        request: &str,
    ) -> Result<TaskExecutionPreparation, StoreError> {
        self.store
            .prepare_reviewed_task_execution(self.scope, request, task, &self.inputs, &self.runtime)
            .await
    }

    async fn start(
        &self,
        preparation: &TaskExecutionPreparation,
        key: &str,
        pack: &[u8],
    ) -> Result<RunReceipt, StoreError> {
        self.store
            .start_reviewed_task_execution(
                self.scope,
                &preparation.task_id,
                &preparation.attempt_id,
                key,
                pack,
                &self.runtime,
            )
            .await
    }

    async fn retained(
        &self,
        preparation: &TaskExecutionPreparation,
        request: &str,
        expected: fn(TaskExecutionPreparation) -> ReviewedTaskReceipt,
    ) -> TestResult {
        let replay = self
            .store
            .reviewed_task_preparation(
                self.scope,
                request,
                &preparation.task_id,
                &self.inputs,
                &self.runtime,
            )
            .await?;
        assert_eq!(replay, Some(expected(preparation.clone())));
        Ok(())
    }
}

pub async fn exercise(fixture: &Fixture, ready: &Operation) -> TestResult {
    let store = &fixture.store;
    let workspace = store
        .create_workspace(&key(), "Reviewed tasks")
        .await?
        .resource;
    let project = store
        .create_project(&key(), &workspace.id, "Task run", "Reviewed execution")
        .await?
        .resource;
    let conversation = store
        .create_conversation(&key(), &workspace.id, &project.id, "Requests")
        .await?
        .resource;
    let scope = PlanScope {
        workspace: &workspace.id,
        project: &project.id,
        conversation: &conversation.id,
    };
    store
        .set_workspace_repository(&key(), scope.workspace, &fixture.repository, true)
        .await?;
    store
        .associate_repository(&key(), scope.workspace, scope.project, &fixture.repository)
        .await?;
    let inputs = ExecutionInputs {
        repository: format!(
            "https://github.com/{}.git",
            ready.frozen.repository_full_name
        ),
        source_ref: "refs/heads/main".into(),
        source_commit: ready.frozen.source_commit.clone(),
        lock_digest: ready.frozen.lock_digest.clone(),
        runtime_image: ready.evidence.candidate_image.clone(),
        max_seconds: 1200,
        max_tokens: 10240,
        upstream_selections: vec![],
    };
    let review = Review {
        store,
        scope,
        inputs,
        runtime: ReviewedRuntime {
            repository_id: fixture.repository.clone(),
            preparation_id: ready.id.clone(),
        },
    };
    verify_commands(fixture, review).await
}

async fn verify_commands(fixture: &Fixture, review: Review<'_>) -> TestResult {
    let store = review.store;
    let scope = review.scope;
    let [accepted, blocked, superseded] = task_ids(&review).await?;
    let request = key();
    assert!(
        store
            .reviewed_task_preparation(scope, &request, &accepted, &review.inputs, &review.runtime)
            .await?
            .is_none()
    );
    let attempt = review.prepare(&accepted, &request).await?;
    assert!(!attempt.attempt_id.is_empty());
    review
        .retained(&attempt, &request, ReviewedTaskReceipt::Pending)
        .await?;
    let blocked_key = key();
    let blocked = review.prepare(&blocked, &blocked_key).await?;
    assert!(blocked.attempt_id.is_empty() && !blocked.blockers.is_empty());
    review
        .retained(&blocked, &blocked_key, ReviewedTaskReceipt::Complete)
        .await?;
    verify_changed_review(&review, &accepted, &request).await;
    let pending = review.prepare(&superseded, &key()).await?;
    assert!(matches!(
        store
            .start_task_execution(
                scope,
                &accepted,
                &attempt.attempt_id,
                &key(),
                b"caller pack"
            )
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    verify_membership(&review, &attempt).await?;
    let start_key = key();
    let receipt = review.start(&attempt, &start_key, b"first pack").await?;
    let run = store
        .get_task_run(scope, &accepted, &attempt.attempt_id)
        .await?;
    assert_eq!(
        run.command.runtime_preparation_id,
        review.runtime.preparation_id
    );

    // Replacing the selection fences a new dispatch. Completed commands still replay.
    let replacement = fixture.start().await?;
    assert_ne!(replacement.id, review.runtime.preparation_id);
    assert!(matches!(
        review.start(&pending, &key(), b"pack").await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let reopened = WorkflowStore::new(std::env::var("AYNI_POSTGRES_RUNTIME_FEASIBILITY_URL")?);
    let review = Review {
        store: &reopened,
        ..review
    };
    review
        .retained(&attempt, &request, ReviewedTaskReceipt::Complete)
        .await?;
    review
        .retained(&blocked, &blocked_key, ReviewedTaskReceipt::Complete)
        .await?;
    let repeated = review
        .start(&attempt, &start_key, b"different encoding of same commit")
        .await?;
    assert_eq!(receipt, repeated);
    let run = reopened
        .get_task_run(scope, &accepted, &attempt.attempt_id)
        .await?;
    assert_eq!(
        run.command.source_pack_digest,
        ayni_orchestrator_events::task_execution::digest(b"first pack")
    );
    reopened
        .cancel_task_execution(scope, &accepted, &attempt.attempt_id, &key())
        .await?;
    Ok(())
}

async fn task_ids(review: &Review<'_>) -> Result<[String; 3], Error> {
    let task = PlanTaskSpecification {
        key: "accepted".into(),
        objective: "Edit README".into(),
        scope: "README.md".into(),
        acceptance_criteria: vec!["Document usage".into()],
        repository: review.inputs.repository.clone(),
        source_ref: review.inputs.source_ref.clone(),
        ..Default::default()
    };
    let content = PlanContent {
        title: "Reviewed tasks".into(),
        objective: "Exercise execution authority".into(),
        scope: "README.md".into(),
        tasks: vec![
            task.clone(),
            PlanTaskSpecification {
                key: "blocked".into(),
                unresolved_inputs: vec!["Awaiting example".into()],
                ..task.clone()
            },
            PlanTaskSpecification {
                key: "superseded".into(),
                ..task
            },
        ],
        ..Default::default()
    };
    let version = review
        .store
        .create_plan(review.scope, &key(), "", &content)
        .await?
        .version;
    let approved = review
        .store
        .approve_plan(
            review.scope,
            &key(),
            &version.plan_id,
            &version.id,
            &version.content_digest,
        )
        .await?;
    let ids = approved
        .tasks
        .into_iter()
        .map(|task| task.id)
        .collect::<Vec<_>>();
    ids.try_into()
        .map_err(|_| "expected three reviewed tasks".into())
}

async fn verify_changed_review(review: &Review<'_>, task: &str, request: &str) {
    for changed in [
        ReviewedRuntime {
            repository_id: key(),
            preparation_id: review.runtime.preparation_id.clone(),
        },
        ReviewedRuntime {
            repository_id: review.runtime.repository_id.clone(),
            preparation_id: key(),
        },
    ] {
        assert!(matches!(
            review
                .store
                .reviewed_task_preparation(review.scope, request, task, &review.inputs, &changed)
                .await,
            Err(StoreError::IdempotencyConflict)
        ));
    }
    let mut changed = review.inputs.clone();
    changed.source_commit = "d".repeat(40);
    assert!(matches!(
        review
            .store
            .reviewed_task_preparation(review.scope, request, task, &changed, &review.runtime)
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
}

async fn verify_membership(review: &Review<'_>, pending: &TaskExecutionPreparation) -> TestResult {
    // A project association has no removal RPC. Model its loss in the disposable fixture.
    let (client, driver) = connect(&std::env::var("AYNI_POSTGRES_FEASIBILITY_URL")?).await?;
    let removed = client.execute("DELETE FROM workflow_project_repositories WHERE workspace_id=$1 AND project_id=$2 AND repository_id=$3",
        &[&review.scope.workspace, &review.scope.project, &review.runtime.repository_id]).await?;
    assert_eq!(removed, 1);
    driver.abort();
    assert!(matches!(
        review.start(pending, &key(), b"pack").await,
        Err(StoreError::TaskExecutionConflict)
    ));
    assert!(matches!(
        review
            .store
            .get_task_run(review.scope, &pending.task_id, &pending.attempt_id)
            .await,
        Err(StoreError::NotFound)
    ));
    review
        .store
        .associate_repository(
            &key(),
            review.scope.workspace,
            review.scope.project,
            &review.runtime.repository_id,
        )
        .await?;
    Ok(())
}
