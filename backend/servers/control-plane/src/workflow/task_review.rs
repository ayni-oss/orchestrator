//! Prepare a catalog-backed task without exposing source credentials or accepting a browser-supplied pack.
use super::{RequestContext, WorkflowStore, plans, repositories, v1};
use ayni_orchestrator_events::task_execution::digest;
use ayni_orchestrator_workflow_postgres::{
    StoreError,
    execution::{ReviewedRuntime, ReviewedTaskReceipt, TaskExecutionPreparation},
    plans::{PlanScope, PlanTaskSpecification},
    store::repositories::{Repository, SourceCredential},
};
use tonic::{Code, Request, Response, Status};
use zeroize::Zeroizing;
mod pack;
mod preflight;

struct Reviewed {
    preview: v1::ReviewTaskRunResponse,
    read_token: Zeroizing<String>,
}

fn reviewed_inputs(
    spec: PlanTaskSpecification,
    source_commit: String,
    lock_digest: String,
    runtime_image: String,
) -> v1::TaskExecutionInputs {
    let limits = spec.reviewed_allowance();
    v1::TaskExecutionInputs {
        repository: spec.repository,
        source_ref: spec.source_ref,
        source_commit,
        lock_digest,
        runtime_image,
        max_seconds: limits.max_seconds,
        max_tokens: limits.max_tokens,
        upstream_selections: vec![],
    }
}

async fn resolve(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    task_id: &str,
    c: &RequestContext,
) -> Result<Reviewed, Status> {
    let admitted = store
        .get_task(scope, task_id)
        .await
        .map_err(|e| c.store(&e))?;
    let spec = admitted.specification;
    if !spec.depends_on.is_empty() {
        return Err(precondition(
            c,
            "Review upstream selections with the trusted task preparation tool.",
        ));
    }
    let config = store
        .task_review_configuration(scope, &spec)
        .await
        .map_err(|e| match e {
            StoreError::InvalidInput("provider_connection") => precondition(
                c,
                "Choose a ready OpenAI connection for this project's engineering runs.",
            ),
            _ => c.store(&e),
        })?;
    let op = store
        .project_task_runtime(scope.workspace, scope.project, &spec.repository)
        .await
        .map_err(|e| match e {
            StoreError::NotFound | StoreError::TaskExecutionConflict => precondition(
                c,
                "Attach this repository to the project and prepare its verified runtime.",
            ),
            _ => c.store(&e),
        })?;
    let selected = store
        .planning_source(scope, &admitted.plan_id)
        .await
        .map_err(|e| c.store(&e))?;
    if selected.as_ref().is_some_and(|source| {
        source.repository_id != op.repository_id
            || source.repository != spec.repository
            || source.source_ref != spec.source_ref
    }) {
        return Err(precondition(
            c,
            "The repository or branch changed. Request a new plan against the intended source.",
        ));
    }
    let (repo, source) =
        repository_source(store, scope, &op.repository_id, &spec.repository, c).await?;
    let github = repositories::github::Github::new(&source).map_err(|e| provider(c, e))?;
    let branch = ayni_orchestrator_events::task_publication::base_branch(&spec.source_ref)
        .ok_or_else(|| precondition(c, "An approved branch reference is required."))?;
    let (commit, tree) = github
        .reviewed_source(repo.installation_id, repo.provider_repository_id, &branch)
        .await
        .map_err(|e| provider(c, e))?;
    if selected.is_some_and(|source| source.commit_sha != commit) {
        return Err(c.status(
            Code::FailedPrecondition,
            v1::ErrorReason::TaskReviewChanged,
            "The branch moved since planning. Request a new plan against the current commit.",
        ));
    }
    let lock = github
        .frozen_blob(&tree, ".ayni.lock")
        .await
        .map_err(|e| provider(c, e))?
        .ok_or_else(|| precondition(c, "The selected commit has no Ayni lock."))?;
    if digest(&lock) != op.frozen.lock_digest {
        return Err(precondition(
            c,
            "Prepare a runtime for the changed Ayni lock.",
        ));
    }
    let preflight = preflight::inspect(
        store,
        scope,
        config,
        (&github, &tree),
        &spec,
        (&commit, &admitted.content_digest),
        c,
    )
    .await?;
    let preview = v1::ReviewTaskRunResponse {
        preflight: Some(preflight),
        repository_id: repo.id,
        preparation_id: op.id,
        inputs: Some(reviewed_inputs(
            spec,
            commit,
            op.frozen.lock_digest,
            op.evidence.candidate_image,
        )),
    };
    Ok(Reviewed {
        preview,
        read_token: tree.into_read_token(),
    })
}
async fn repository_source(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    repository_id: &str,
    url: &str,
    c: &RequestContext,
) -> Result<(Repository, SourceCredential), Status> {
    let (repo, revision) = store
        .publication_repository(scope.workspace, scope.project, repository_id, url)
        .await
        .map_err(|e| c.store(&e))?;
    let source = store
        .repository_source(&repo.connection_id, revision)
        .await
        .map_err(|e| c.store(&e))?;
    Ok((repo, source))
}

fn precondition(c: &RequestContext, message: &str) -> Status {
    c.status(
        Code::FailedPrecondition,
        v1::ErrorReason::FailedPrecondition,
        message,
    )
}

fn provider(c: &RequestContext, reason: &'static str) -> Status {
    use v1::ErrorReason;
    let (code, detail) = match reason {
        "github_unavailable" => (Code::Unavailable, ErrorReason::RepositorySourceUnavailable),
        "github_rate_limited" => (
            Code::ResourceExhausted,
            ErrorReason::RepositorySourceUnavailable,
        ),
        "source_bounds_exceeded" => (Code::ResourceExhausted, ErrorReason::BoundExceeded),
        _ => (Code::FailedPrecondition, ErrorReason::FailedPrecondition),
    };
    c.status(code, detail, reason)
}

pub(super) async fn review(
    store: &WorkflowStore,
    request: Request<v1::ReviewTaskRunRequest>,
) -> Result<Response<v1::ReviewTaskRunResponse>, Status> {
    let c = RequestContext::new(&request);
    let r = request.into_inner();
    let scope = plans::scope(&r.workspace_id, &r.project_id, &r.conversation_id);
    Ok(c.response(resolve(store, scope, &r.task_id, &c).await?.preview))
}

fn response(
    c: &RequestContext,
    prep: TaskExecutionPreparation,
) -> Response<v1::StartReviewedTaskResponse> {
    c.response(v1::StartReviewedTaskResponse {
        preparation: Some(plans::preparation(prep)),
    })
}

pub(super) async fn start(
    store: &WorkflowStore,
    request: Request<v1::StartReviewedTaskRequest>,
) -> Result<Response<v1::StartReviewedTaskResponse>, Status> {
    let c = RequestContext::new(&request);
    let req = request.into_inner();
    let task = req
        .task
        .ok_or_else(|| c.store(&StoreError::InvalidInput("task")))?;
    let expected = req
        .review
        .ok_or_else(|| c.store(&StoreError::InvalidInput("review")))?;
    let scope = plans::scope(&task.workspace_id, &task.project_id, &task.conversation_id);
    let inputs = plans::execution_inputs(expected.inputs.clone(), &c)?;
    let runtime = ReviewedRuntime {
        repository_id: expected.repository_id.clone(),
        preparation_id: expected.preparation_id.clone(),
    };
    let previous = store
        .reviewed_task_preparation(
            scope,
            &req.idempotency_key,
            &task.task_id,
            &inputs,
            &runtime,
        )
        .await
        .map_err(|e| c.store(&e))?;
    let (prep, token) = match previous {
        Some(ReviewedTaskReceipt::Complete(prep)) => return Ok(response(&c, prep)),
        Some(ReviewedTaskReceipt::Pending(prep)) => {
            // The preparation already froze the approved commit. Resume its pack read by SHA.
            let (repo, source) =
                repository_source(store, scope, &runtime.repository_id, &inputs.repository, &c)
                    .await?;
            let token = repositories::installation_read_token(
                &source,
                repo.installation_id,
                repo.provider_repository_id,
            )
            .await
            .map_err(|e| provider(&c, e))?;
            (prep, Zeroizing::new(token))
        }
        None => {
            let reviewed = resolve(store, scope, &task.task_id, &c).await?;
            if reviewed.preview != expected {
                return Err(c.status(
                    Code::FailedPrecondition,
                    v1::ErrorReason::TaskReviewChanged,
                    "Task inputs changed. Review the current commit and runtime.",
                ));
            }
            let preflight = reviewed
                .preview
                .preflight
                .as_ref()
                .ok_or_else(|| precondition(&c, "Review execution limits again."))?;
            if !preflight.blockers.is_empty() {
                return Err(precondition(&c, &preflight.blockers.join(" ")));
            }
            let prep = store
                .prepare_checked_task_execution(
                    scope,
                    &req.idempotency_key,
                    &task.task_id,
                    &inputs,
                    &runtime,
                    (&preflight.configuration_revision_id, &preflight.goal_digest),
                )
                .await
                .map_err(|e| c.store(&e))?;
            (prep, reviewed.read_token)
        }
    };
    if !prep.attempt_id.is_empty() {
        let bytes = pack::snapshot(&inputs.repository, &inputs.source_commit, &token)
            .await
            .map_err(|e| e.status(&c))?;
        store
            .start_reviewed_task_execution(
                scope,
                &task.task_id,
                &prep.attempt_id,
                &format!("start-{}", prep.attempt_id),
                &bytes,
                &runtime,
            )
            .await
            .map_err(|e| c.store(&e))?;
    }
    Ok(response(&c, prep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_workflow_postgres::plans::TaskExecutionAllowance;

    #[test]
    fn review_uses_exact_numeric_allowance_and_never_interprets_prose() {
        let review = |allowance| {
            reviewed_inputs(
                PlanTaskSpecification {
                    execution_limits: "Allow 42 tokens".into(),
                    allowance,
                    ..Default::default()
                },
                "a".repeat(40),
                "lock".into(),
                "runtime".into(),
            )
        };
        let inputs = review(None);
        assert_eq!((inputs.max_seconds, inputs.max_tokens), (1_200, 10_240));
        let inputs = review(Some(TaskExecutionAllowance {
            max_seconds: 425,
            max_tokens: 8_100,
        }));
        assert_eq!((inputs.max_seconds, inputs.max_tokens), (425, 8_100));
    }
}
