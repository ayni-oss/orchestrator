use super::{Error, Fixture, Operation, TestResult, key};
use ayni_orchestrator_events::task_execution::SupervisorRequest;
use ayni_orchestrator_workflow_postgres::{
    StoreError, WorkflowStore,
    execution::{ExecutionInputs, ReviewedRuntime, ReviewedTaskReceipt, TaskExecutionPreparation},
    plans::{
        PlanContent, PlanScope, PlanTaskSpecification, PlanVersion, TaskExecutionAllowance,
        TaskReviewBlocker,
    },
    store::{
        repositories::{Connect, ObservedRepository},
        research::{Admission, Request},
        task_recovery::{ConfirmRecovery, ProposalInput, RecoveryInput},
        task_runs::RunReceipt,
    },
};

struct Review<'a> {
    store: &'a WorkflowStore,
    scope: PlanScope<'a>,
    inputs: ExecutionInputs,
    runtime: ReviewedRuntime,
}

impl Review<'_> {
    async fn assert_review_blockers(
        &self,
        version: &PlanVersion,
        expected: &[TaskReviewBlocker],
    ) -> TestResult {
        let validation = self
            .store
            .validate_plan_version(
                self.scope,
                &version.plan_id,
                &version.id,
                &version.content_digest,
            )
            .await?;
        assert_eq!(validation.tasks.len(), 1);
        assert_eq!(validation.tasks[0].review_blockers, expected);
        assert!(validation.approval_blockers.is_empty());
        Ok(())
    }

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
        max_seconds: 425,
        max_tokens: 8_100,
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
    Box::pin(verify_commands(fixture, review)).await
}

async fn verify_commands(fixture: &Fixture, review: Review<'_>) -> TestResult {
    let store = review.store;
    let scope = review.scope;
    let [accepted, blocked, superseded, helper] = task_ids(&review).await?;
    verify_allowance(&review, &accepted).await?;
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
    let plan = store.get_task(scope, &accepted).await?.plan_id;
    let snapshot = store.get_plan_run(scope, &plan).await?;
    assert_eq!(snapshot.tasks[0].preparation_key, request);
    assert_eq!(snapshot.tasks[0].preparation.as_ref(), Some(&attempt));
    assert!(snapshot.tasks[0].state.is_empty());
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
    let draft = verify_membership(&review, &attempt, &helper).await?;
    verify_ambiguous_repository(fixture, &review, &draft).await?;
    let start_key = key();
    let receipt = review.start(&attempt, &start_key, b"first pack").await?;
    let run = store
        .get_task_run(scope, &accepted, &attempt.attempt_id)
        .await?;
    assert_eq!(run.command.max_seconds, review.inputs.max_seconds);
    assert_eq!(run.command.max_tokens, review.inputs.max_tokens);
    assert_eq!(
        run.command.runtime_preparation_id,
        review.runtime.preparation_id
    );

    // Replacing the selection fences a new dispatch. Completed commands still replay.
    let replacement = fixture.start().await?;
    assert_ne!(replacement.id, review.runtime.preparation_id);
    let replaced = store
        .repository_readiness(
            scope.workspace,
            scope.project,
            &review.runtime.repository_id,
        )
        .await?;
    assert!(replaced.project_associated && replaced.preparation_id.is_none());
    review
        .assert_review_blockers(&draft, &[TaskReviewBlocker::VerifiedRuntimeRequired])
        .await?;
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
    reject_stale_recovery(&review, &attempt).await
}

async fn reject_stale_recovery(
    review: &Review<'_>,
    attempt: &TaskExecutionPreparation,
) -> TestResult {
    let store = review.store;
    let scope = review.scope;
    let claimed = store
        .task_supervisor(&SupervisorRequest::Poll)
        .await?
        .ok_or("claim missing")?;
    assert_eq!(claimed.command.attempt_id, attempt.attempt_id);
    let stopped = store
        .task_supervisor(&SupervisorRequest::Stopped {
            attempt_id: attempt.attempt_id.clone(),
            generation: claimed.generation,
            pod_uid: claimed.pod_uid,
        })
        .await?
        .ok_or("stop missing")?;
    assert_eq!(stopped.state, "interrupted");
    let feedback = store
        .list_task_feedback(scope.workspace, scope.project, scope.conversation, "", 32)
        .await?
        .feedback
        .into_iter()
        .find(|f| f.attempt_id == attempt.attempt_id)
        .ok_or("missing interruption feedback")?;
    let proposal = store
        .record_task_recovery(
            scope,
            &attempt.task_id,
            &attempt.attempt_id,
            &key(),
            &RecoveryInput::Proposal(ProposalInput {
                feedback_id: feedback.id,
                explanation: "Continue the interrupted run".into(),
                action: "continue".into(),
                additional_seconds: 300,
                additional_tokens: 4096,
            }),
        )
        .await?;
    let request = ConfirmRecovery {
        key: &key(),
        proposal_id: &proposal.id,
        proposal_digest: &proposal.content_digest,
        acknowledge_uncertainty: false,
    };
    assert!(matches!(
        store
            .confirm_task_recovery(scope, &attempt.task_id, &request)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    assert_eq!(
        store.get_task_execution(scope, &attempt.task_id).await?,
        Some(attempt.clone()),
    );
    Ok(())
}

fn reviewed_task(review: &Review<'_>) -> PlanTaskSpecification {
    PlanTaskSpecification {
        key: "accepted".into(),
        objective: "Edit README".into(),
        scope: "README.md".into(),
        acceptance_criteria: vec!["Document usage".into()],
        repository: review.inputs.repository.clone(),
        source_ref: review.inputs.source_ref.clone(),
        allowance: Some(TaskExecutionAllowance {
            max_seconds: review.inputs.max_seconds,
            max_tokens: review.inputs.max_tokens,
        }),
        ..Default::default()
    }
}

async fn task_ids(review: &Review<'_>) -> Result<[String; 4], Error> {
    let task = reviewed_task(review);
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
                ..task.clone()
            },
            PlanTaskSpecification {
                key: "helper".into(),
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
        .map_err(|_| "expected four reviewed tasks".into())
}

async fn verify_allowance(review: &Review<'_>, task: &str) -> TestResult {
    let store = review.store;
    let scope = review.scope;
    for changed in [
        ExecutionInputs {
            max_seconds: review.inputs.max_seconds + 1,
            ..review.inputs.clone()
        },
        ExecutionInputs {
            max_tokens: review.inputs.max_tokens - 1,
            ..review.inputs.clone()
        },
    ] {
        assert!(matches!(
            store
                .prepare_task_execution(scope, &key(), task, &changed)
                .await,
            Err(StoreError::InvalidInput("approved_execution_inputs"))
        ));
        assert!(matches!(
            store
                .prepare_reviewed_task_execution(scope, &key(), task, &changed, &review.runtime)
                .await,
            Err(StoreError::InvalidInput("approved_execution_inputs"))
        ));
    }
    assert!(store.get_task_execution(scope, task).await?.is_none());
    let blocked = store
        .prepare_task_execution(scope, &key(), task, &ExecutionInputs::default())
        .await?;
    assert!(blocked.attempt_id.is_empty() && !blocked.blockers.is_empty());
    assert_eq!(store.get_task_execution(scope, task).await?, Some(blocked));
    Ok(())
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

async fn verify_research_grant(store: &WorkflowStore, research: Request<'_>) -> TestResult {
    // Workspace research is independent of task execution grants.
    assert!(matches!(
        store.research_target(research).await?,
        Admission::Resolve(_)
    ));
    assert!(matches!(
        store
            .research_target(Request {
                branch: "task/foreign",
                ..research
            })
            .await,
        Err(StoreError::InvalidInput("branch"))
    ));
    assert!(matches!(
        store
            .research_target(Request {
                publication_id: &key(),
                ..research
            })
            .await,
        Err(StoreError::InvalidInput("publication_id"))
    ));
    Ok(())
}

async fn verify_membership(
    review: &Review<'_>,
    pending: &TaskExecutionPreparation,
    helper: &str,
) -> Result<PlanVersion, Error> {
    let store = review.store;
    let scope = review.scope;
    let repository = &review.runtime.repository_id;
    let content = PlanContent {
        title: "Check current readiness".into(),
        objective: "Edit README".into(),
        scope: "README.md".into(),
        tasks: vec![PlanTaskSpecification {
            source_paths: vec!["README.md".into()],
            ..reviewed_task(review)
        }],
        ..Default::default()
    };
    let draft = store
        .create_plan(scope, &key(), "", &content)
        .await?
        .version;
    review.assert_review_blockers(&draft, &[]).await?;
    let ready = store
        .repository_readiness(scope.workspace, scope.project, repository)
        .await?;
    assert!(ready.project_associated && ready.source_ready);
    assert_eq!(
        ready.preparation_id.as_ref(),
        Some(&review.runtime.preparation_id)
    );
    let request_key = key();
    let research = Request {
        scope,
        key: &request_key,
        content: "Inspect README",
        repository_id: repository,
        branch: "main",
        publication_id: "",
    };
    let Admission::Resolve(target) = store.research_target(research).await? else {
        return Err("unexpected replay".into());
    };
    let mut snapshot = target.snapshot;
    assert_eq!(snapshot.source_ref, "refs/heads/main");
    assert_eq!(snapshot.repository, review.inputs.repository);
    snapshot.commit_sha.clone_from(&review.inputs.source_commit);
    let raw = store
        .prepare_task_execution(scope, &key(), helper, &review.inputs)
        .await?;
    store
        .set_workspace_repository(&key(), scope.workspace, repository, false)
        .await?;
    assert!(matches!(
        store.research_target(research).await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store.send_researched(research, &snapshot, None).await,
        Err(StoreError::NotFound)
    ));
    review
        .assert_review_blockers(&draft, &[TaskReviewBlocker::WorkspaceAccessRequired])
        .await?;
    assert!(matches!(
        review.start(pending, &key(), b"pack").await,
        Err(StoreError::TaskExecutionConflict)
    ));
    store
        .set_workspace_repository(&key(), scope.workspace, repository, true)
        .await?;
    let restored = store
        .repository_readiness(scope.workspace, scope.project, repository)
        .await?;
    assert!(restored.source_ready && !restored.project_associated);
    verify_research_grant(store, research).await?;
    assert_eq!(restored.preparation_id, ready.preparation_id);
    review
        .assert_review_blockers(&draft, &[TaskReviewBlocker::ProjectAssociationRequired])
        .await?;
    assert!(matches!(
        store
            .start_task_execution(scope, helper, &raw.attempt_id, &key(), b"caller pack")
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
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
    store
        .associate_repository(&key(), scope.workspace, scope.project, repository)
        .await?;
    review.assert_review_blockers(&draft, &[]).await?;
    Ok(draft)
}

async fn verify_ambiguous_repository(
    fixture: &Fixture,
    review: &Review<'_>,
    draft: &PlanVersion,
) -> TestResult {
    let store = review.store;
    let scope = review.scope;
    let request = key();
    let provider = u64::try_from(uuid::Uuid::new_v4().as_u128() % 1_000_000_000_000)? + 1;
    store
        .begin_repository_connect(Connect {
            key: &request,
            connection_id: &fixture.source,
            expected_revision: 1,
            installation_id: 123,
            provider_repository_id: provider,
        })
        .await?;
    let duplicate = store
        .finish_repository_connect(
            &request,
            Ok(ObservedRepository {
                provider_repository_id: provider,
                full_name: "fixture/runtime".into(),
                default_branch: "main".into(),
                private: true,
            }),
        )
        .await?
        .repository
        .ok_or("missing duplicate repository")?;
    store
        .set_workspace_repository(&key(), scope.workspace, &duplicate.id, true)
        .await?;
    review.assert_review_blockers(draft, &[]).await?;
    store
        .associate_repository(&key(), scope.workspace, scope.project, &duplicate.id)
        .await?;
    review
        .assert_review_blockers(draft, &[TaskReviewBlocker::WorkspaceAccessRequired])
        .await?;
    store
        .set_workspace_repository(&key(), scope.workspace, &duplicate.id, false)
        .await?;
    review.assert_review_blockers(draft, &[]).await
}
