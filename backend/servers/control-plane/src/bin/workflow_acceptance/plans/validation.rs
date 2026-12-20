//! Exercise exact plan validation before revision, after revision and after approval.
use super::{Client, Result, Scope};
use ayni_orchestrator_api::v1::{
    ApprovePlanRequest, CreatePlanRequest, PlanApprovalBlocker as Approval, PlanContent,
    PlanTaskSpecification, PlanVersion, TaskExecutionAllowance, TaskReviewBlocker as Review,
    ValidatePlanVersionRequest,
};
use tonic::Code;
use uuid::Uuid;

const LIMITS: TaskExecutionAllowance = TaskExecutionAllowance {
    max_seconds: 300,
    max_tokens: 4_000,
};

pub(super) fn draft(scope: &Scope) -> CreatePlanRequest {
    CreatePlanRequest {
        workspace_id: scope.workspace.clone(),
        project_id: scope.project.clone(),
        conversation_id: scope.conversation.clone(),
        idempotency_key: Uuid::now_v7().to_string(),
        content: Some(PlanContent {
            title: "Retained acceptance plan".into(),
            objective: "Retain exact review and admission through outages".into(),
            scope: "Plan review".into(),
            unresolved_questions: vec!["What must the second task preserve?".into()],
            tasks: vec![
                PlanTaskSpecification {
                    key: "first".into(),
                    objective: "Retain first task".into(),
                    scope: "Retained origin".into(),
                    acceptance_criteria: vec!["Original identities survive restart".into()],
                    unresolved_inputs: vec!["Verify source commit".into()],
                    ..Default::default()
                },
                PlanTaskSpecification {
                    key: "second".into(),
                    objective: "Retain second task".into(),
                    scope: "Retained origin".into(),
                    repository: "https://github.com/ayni-oss/sandbox.git".into(),
                    source_ref: "refs/heads/main".into(),
                    depends_on: vec!["first".into()],
                    allowance: Some(LIMITS),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(super) fn approval(version: &PlanVersion) -> ApprovePlanRequest {
    ApprovePlanRequest {
        workspace_id: version.workspace_id.clone(),
        project_id: version.project_id.clone(),
        conversation_id: version.conversation_id.clone(),
        idempotency_key: Uuid::now_v7().to_string(),
        plan_id: version.plan_id.clone(),
        expected_version_id: version.id.clone(),
        content_digest: version.content_digest.clone(),
    }
}

fn validation(version: &PlanVersion) -> ValidatePlanVersionRequest {
    ValidatePlanVersionRequest {
        workspace_id: version.workspace_id.clone(),
        project_id: version.project_id.clone(),
        conversation_id: version.conversation_id.clone(),
        plan_id: version.plan_id.clone(),
        expected_version_id: version.id.clone(),
        content_digest: version.content_digest.clone(),
    }
}

pub(super) async fn check_rejections(
    client: &mut Client,
    previous: &PlanVersion,
    head: &PlanVersion,
) -> Result {
    let mut wrong_digest = validation(head);
    wrong_digest
        .content_digest
        .clone_from(&previous.content_digest);
    let mut other_project = validation(head);
    other_project.project_id = Uuid::now_v7().to_string();
    for (request, expected) in [
        (validation(previous), Code::Aborted),
        (wrong_digest, Code::FailedPrecondition),
        (other_project, Code::NotFound),
    ] {
        let error = client
            .validate_plan_version(request)
            .await
            .err()
            .ok_or("validation accepted a stale or unrelated plan")?;
        if error.code() != expected {
            return Err(format!(
                "expected {expected:?} from validation, got {:?}",
                error.code()
            )
            .into());
        }
    }
    Ok(())
}

pub(super) async fn check(
    client: &mut Client,
    version: &PlanVersion,
    expected: &[Approval],
) -> Result {
    let report = client
        .validate_plan_version(validation(version))
        .await?
        .into_inner();
    if (&report.plan_id, &report.version_id, &report.content_digest)
        != (&version.plan_id, &version.id, &version.content_digest)
    {
        return Err("validation returned a different reviewed version".into());
    }
    if report.approval_blockers.len() != expected.len()
        || !expected
            .iter()
            .all(|item| report.approval_blockers.contains(&i32::from(*item)))
    {
        return Err("validation lost approval blockers".into());
    }
    let [first, second] = report.tasks.as_slice() else {
        return Err("validation lost the reviewed task set".into());
    };
    if first.task_key != "first"
        || first.missing_acceptance_criteria
        || second.task_key != "second"
        || second.missing_acceptance_criteria
            != expected.contains(&Approval::MissingAcceptanceCriteria)
    {
        return Err("validation misidentified the task missing criteria".into());
    }
    if first.allowance
        != Some(TaskExecutionAllowance {
            max_seconds: 1_200,
            max_tokens: 10_240,
        })
        || second.allowance != Some(LIMITS)
    {
        return Err("validation changed default or explicit task allowances".into());
    }
    check_review(
        &first.review_blockers,
        &[
            Review::UnresolvedInputs,
            Review::RepositoryRequired,
            Review::BranchRequired,
        ],
    )?;
    check_review(
        &second.review_blockers,
        &[
            Review::WorkspaceAccessRequired,
            Review::UpstreamSelectionRequired,
        ],
    )
}

fn check_review(actual: &[i32], expected: &[Review]) -> Result {
    if actual.len() != expected.len()
        || !expected
            .iter()
            .all(|item| actual.contains(&i32::from(*item)))
    {
        return Err("validation lost or conflated task review blockers".into());
    }
    Ok(())
}
