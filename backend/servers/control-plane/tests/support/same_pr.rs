//! Generated-client publication acceptance with deterministic worker callbacks.
use super::TestResult;
use ayni_orchestrator_api::v1::{
    self, project_conversation_service_client::ProjectConversationServiceClient,
    project_service_client::ProjectServiceClient,
};
use ayni_orchestrator_events::{
    task_execution::digest, task_publication::PublicationSupervisorRequest,
};
use ayni_orchestrator_workflow_postgres::WorkflowStore;
use tonic::{Code, transport::Channel};
use uuid::Uuid;

#[path = "run_snapshots.rs"]
mod snapshots;
#[path = "same_pr_workers.rs"]
mod workers;

const REPOSITORY: &str = "https://github.com/fixture/reviewed-publication.git";
const PR_URL: &str = "https://github.com/fixture/reviewed-publication/pull/7";
const PR_NUMBER: u64 = 7;

type Client = ProjectConversationServiceClient<Channel>;

pub async fn exercise(
    address: std::net::SocketAddr,
    channel: Channel,
    store: &WorkflowStore,
) -> TestResult {
    let mut projects = ProjectServiceClient::new(channel.clone());
    let mut client = Client::new(channel);
    let workspace = projects
        .create_workspace(v1::CreateWorkspaceRequest {
            idempotency_key: key(),
            display_name: "Publication acceptance".into(),
        })
        .await?
        .into_inner()
        .workspace
        .ok_or("workspace missing")?;
    let project = projects
        .create_project(v1::CreateProjectRequest {
            idempotency_key: key(),
            workspace_id: workspace.id.clone(),
            display_name: "Same-PR delivery".into(),
            goal: "Verify generated-client delivery and revision".into(),
        })
        .await?
        .into_inner()
        .project
        .ok_or("project missing")?;
    let conversation = client
        .create_conversation(v1::CreateConversationRequest {
            idempotency_key: key(),
            workspace_id: workspace.id.clone(),
            project_id: project.id.clone(),
            title: "Publication review".into(),
        })
        .await?
        .into_inner()
        .conversation
        .ok_or("conversation missing")?;
    let scope = v1::GetTaskAttemptRequest {
        workspace_id: workspace.id,
        project_id: project.id,
        conversation_id: conversation.id,
        ..Default::default()
    };

    let (plan, first_attempt) = prepare_task(
        &mut client,
        &scope,
        "",
        "Add a README example",
        "refs/heads/main",
        &"a".repeat(40),
    )
    .await?;
    snapshots::queued(&mut client, &first_attempt, &plan).await?;
    let pending = v1::ReviewTaskPublicationRequest {
        attempt: Some(first_attempt.clone()),
        idempotency_key: key(),
    };
    let error = client
        .review_task_publication(pending)
        .await
        .err()
        .ok_or("unfinished attempt was eligible for publication")?;
    assert_eq!(error.code(), Code::FailedPrecondition);
    workers::complete_task(store, &first_attempt, "Example").await?;
    drop(client);
    let mut client = Client::new(super::connect(address).await?);
    snapshots::completed(&mut client, &first_attempt, &plan).await?;
    let first = publish(&mut client, store, first_attempt, &"b".repeat(40), None).await?;

    let (revision, follow_up) = prepare_task(
        &mut client,
        &scope,
        &plan,
        "Clarify the README example",
        &format!("refs/heads/{}", first.branch),
        &first.commit_sha,
    )
    .await?;
    snapshots::pages(&mut client, &follow_up, &revision).await?;
    workers::complete_task(store, &follow_up, "Clearer example").await?;
    let updated = publish(
        &mut client,
        store,
        follow_up.clone(),
        &"c".repeat(40),
        Some(&first),
    )
    .await?;
    let observed = snapshots::read(&mut client, &follow_up, &revision).await?;
    assert_eq!(observed.tasks[0].commit_sha, updated.commit_sha);
    assert_eq!(observed.tasks[0].pr_url, updated.pr_url);
    assert_ne!(updated.publication_id, first.publication_id);
    assert_eq!(updated.pr_number, first.pr_number);
    assert_eq!(updated.pr_url, first.pr_url);
    assert_eq!(updated.repository, first.repository);
    assert_eq!(updated.branch, first.branch);
    assert_eq!(updated.base_branch, first.base_branch);
    assert_ne!(updated.commit_sha, first.commit_sha);
    Ok(())
}

async fn approve_task(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    follows_plan_id: &str,
    objective: &str,
    source_ref: &str,
) -> TestResult<(String, String)> {
    let allowance = v1::TaskExecutionAllowance {
        max_seconds: 600,
        max_tokens: 10_000,
    };
    let command = v1::CreatePlanRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        idempotency_key: key(),
        follows_plan_id: follows_plan_id.into(),
        content: Some(v1::PlanContent {
            title: objective.into(),
            objective: objective.into(),
            scope: "README.md".into(),
            tasks: vec![v1::PlanTaskSpecification {
                key: "readme".into(),
                allowance: Some(allowance),
                objective: objective.into(),
                scope: "README.md".into(),
                acceptance_criteria: vec![objective.into()],
                repository: REPOSITORY.into(),
                source_ref: source_ref.into(),
                source_paths: vec!["README.md".into()],
                engineering: Some(v1::EngineeringGrant {
                    read: vec!["README.md".into()],
                    edit: vec!["README.md".into()],
                    max_rounds: 1,
                    checks: vec![v1::BehaviorProbe {
                        id: "example".into(),
                        bin: "verify-example".into(),
                        args: vec!["README.md".into()],
                        expected_stdout: "ok\n".into(),
                        expect_success: true,
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }),
    };
    let receipt = client.create_plan(command.clone()).await?.into_inner();
    assert_eq!(client.create_plan(command).await?.into_inner(), receipt);
    let plan = receipt.version.ok_or("plan version missing")?;
    assert_eq!(
        plan.content.as_ref().ok_or("content missing")?.tasks[0].allowance,
        Some(allowance)
    );
    let command = v1::ApprovePlanRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        idempotency_key: key(),
        plan_id: plan.plan_id.clone(),
        expected_version_id: plan.id,
        content_digest: plan.content_digest,
    };
    let receipt = client.approve_plan(command.clone()).await?.into_inner();
    assert_eq!(client.approve_plan(command).await?.into_inner(), receipt);
    let task = receipt
        .tasks
        .into_iter()
        .next()
        .ok_or("approved task missing")?;
    assert_eq!(
        task.specification
            .as_ref()
            .ok_or("task spec missing")?
            .allowance,
        Some(allowance)
    );
    Ok((plan.plan_id, task.id))
}

async fn prepare_task(
    client: &mut Client,
    scope: &v1::GetTaskAttemptRequest,
    follows_plan_id: &str,
    objective: &str,
    source_ref: &str,
    source_commit: &str,
) -> TestResult<(String, v1::GetTaskAttemptRequest)> {
    let (plan_id, task_id) =
        approve_task(client, scope, follows_plan_id, objective, source_ref).await?;
    // The test supplies trusted source evidence. ReviewTaskRun acquires real
    // GitHub source and is outside this deterministic publication fixture.
    let command = v1::PrepareTaskExecutionRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        task_id: task_id.clone(),
        idempotency_key: key(),
        inputs: Some(v1::TaskExecutionInputs {
            repository: REPOSITORY.into(),
            source_ref: source_ref.into(),
            source_commit: source_commit.into(),
            lock_digest: digest(b"fixture lock"),
            runtime_image: format!("fixture/runtime@{}", digest(b"fixture image")),
            max_seconds: 600,
            max_tokens: 10_000,
            upstream_selections: vec![],
        }),
    };
    let receipt = client
        .prepare_task_execution(command.clone())
        .await?
        .into_inner();
    assert_eq!(
        client.prepare_task_execution(command).await?.into_inner(),
        receipt
    );
    let prepared = receipt.preparation.ok_or("coding preparation missing")?;
    assert!(prepared.blockers.is_empty(), "{:?}", prepared.blockers);
    let attempt = v1::GetTaskAttemptRequest {
        task_id,
        attempt_id: prepared.attempt_id,
        ..scope.clone()
    };
    let command = v1::StartTaskExecutionRequest {
        workspace_id: scope.workspace_id.clone(),
        project_id: scope.project_id.clone(),
        conversation_id: scope.conversation_id.clone(),
        task_id: attempt.task_id.clone(),
        attempt_id: attempt.attempt_id.clone(),
        idempotency_key: key(),
        source_pack: b"publication fixture pack".to_vec(),
    };
    let receipt = client
        .start_task_execution(command.clone())
        .await?
        .into_inner();
    assert_eq!(
        client.start_task_execution(command).await?.into_inner(),
        receipt
    );
    Ok((plan_id, attempt))
}

async fn publish(
    client: &mut Client,
    store: &WorkflowStore,
    attempt: v1::GetTaskAttemptRequest,
    new_head: &str,
    original: Option<&v1::TaskPublication>,
) -> TestResult<v1::TaskPublication> {
    let review = client
        .review_task_publication(v1::ReviewTaskPublicationRequest {
            attempt: Some(attempt.clone()),
            idempotency_key: key(),
        })
        .await?
        .into_inner();
    let prior = client
        .get_task_attempt(attempt.clone())
        .await?
        .into_inner()
        .attempt
        .ok_or("attempt missing after review")?;
    assert!(prior.publication.is_none(), "review admitted publication");
    assert_eq!(review.repository, REPOSITORY);
    assert_eq!(review.base_branch, "main");
    assert_eq!(review.existing_pr_number, original.map(|pr| pr.pr_number));
    if let Some(pr) = original {
        assert_eq!(review.branch, pr.branch);
        assert_eq!(review.source_ref, format!("refs/heads/{}", pr.branch));
        assert_eq!(review.source_commit, pr.commit_sha);
    }
    let request = review.request.ok_or("frozen publication request missing")?;
    assert_eq!(request.expected_patch_digest, prior.patch_digest);
    assert_eq!(request.expected_quality_digest, prior.quality_digest);
    let started = client
        .start_task_publication(request.clone())
        .await?
        .into_inner();
    let receipt = started
        .receipt
        .as_ref()
        .ok_or("publication receipt missing")?;
    let pod_uid = key();
    let run = store
        .publication_supervisor(
            &attempt.workspace_id,
            REPOSITORY,
            &PublicationSupervisorRequest::Poll {
                workspace_id: attempt.workspace_id.clone(),
                repository: REPOSITORY.into(),
                pod_uid: pod_uid.clone(),
            },
        )
        .await?
        .ok_or("publication work missing")?;
    assert_eq!(run.command.publication_id, receipt.publication_id);
    assert_eq!(run.command.branch, review.branch);
    assert_eq!(run.command.base_branch, review.base_branch);
    assert_eq!(run.command.source_commit, review.source_commit);
    assert_eq!(run.command.title, review.title);
    assert_eq!(run.command.body, review.body);
    assert_eq!(run.command.commit_message, review.commit_message);
    match (original, run.command.revision_target.as_ref()) {
        (Some(pr), Some(target)) => {
            assert_eq!(target.publication_id, pr.publication_id);
            assert_eq!(target.pr_number, pr.pr_number);
            assert_eq!(target.base_branch, pr.base_branch);
        }
        (None, None) => {}
        _ => return Err("publication command changed the reviewed revision target".into()),
    }
    workers::report_publication(store, &run, &pod_uid, new_head).await?;
    assert_eq!(
        client.start_task_publication(request).await?.into_inner(),
        started
    );
    let observed = client
        .get_task_attempt(attempt)
        .await?
        .into_inner()
        .attempt
        .ok_or("completed attempt missing")?;
    assert_eq!(observed.execution_outcome, "completed");
    assert_eq!(
        observed.quality.ok_or("managed quality missing")?.state,
        "passed"
    );
    let publication = observed
        .publication
        .ok_or("publication missing after forge report")?;
    assert_eq!(publication.state, "draft");
    assert_eq!(publication.commit_sha, new_head);
    assert_eq!(publication.pr_number, PR_NUMBER);
    assert_eq!(publication.pr_url, PR_URL);
    Ok(publication)
}

fn key() -> String {
    Uuid::now_v7().to_string()
}
