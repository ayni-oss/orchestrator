//! Prepare a catalog-backed task without exposing source credentials or accepting a browser-supplied pack.
use super::{RequestContext, WorkflowStore, plans, repositories, v1};
use ayni_orchestrator_events::task_execution::digest;
use ayni_orchestrator_workflow_postgres::{
    execution::ExecutionInputs,
    store::repositories::{Repository, SourceCredential},
};
use tonic::{Request, Response, Status};
mod pack;

struct Reviewed {
    preview: v1::ReviewTaskRunResponse,
    repo: Repository,
    source: SourceCredential,
}

async fn resolve(
    store: &WorkflowStore,
    task: &v1::GetTaskRequest,
    c: &RequestContext,
) -> Result<Reviewed, Status> {
    let s = plans::scope(&task.workspace_id, &task.project_id, &task.conversation_id);
    let admitted = store
        .get_task(s, &task.task_id)
        .await
        .map_err(|e| c.store(&e))?;
    let spec = admitted.specification;
    if !spec.depends_on.is_empty() {
        return Err(Status::failed_precondition(
            "Review upstream selections with the trusted task preparation tool.",
        ));
    }
    let op = store
        .project_task_runtime(s.workspace, s.project, &spec.repository)
        .await
        .map_err(|_| {
            Status::failed_precondition(
                "Attach this repository to the project and prepare its verified runtime.",
            )
        })?;
    let (repo, rev) = store
        .publication_repository(s.workspace, &op.repository_id, &spec.repository)
        .await
        .map_err(|e| c.store(&e))?;
    let source = store
        .repository_source(&repo.connection_id, rev)
        .await
        .map_err(|e| c.store(&e))?;
    let github = repositories::github::Github::new(&source).map_err(provider)?;
    let branch = ayni_orchestrator_events::task_publication::base_branch(&spec.source_ref)
        .ok_or_else(|| Status::failed_precondition("An approved branch reference is required."))?;
    let (_, commit) = github
        .default_commit(repo.installation_id, repo.provider_repository_id, &branch)
        .await
        .map_err(provider)?;
    let tree = github
        .frozen_source(repo.installation_id, repo.provider_repository_id, &commit)
        .await
        .map_err(provider)?;
    let lock = github
        .frozen_blob(&tree, ".ayni.lock")
        .await
        .map_err(provider)?
        .ok_or_else(|| Status::failed_precondition("The selected commit has no Ayni lock."))?;
    if digest(&lock) != op.frozen.lock_digest {
        return Err(Status::failed_precondition(
            "Prepare a runtime for the changed Ayni lock.",
        ));
    }
    let preview = v1::ReviewTaskRunResponse {
        repository_id: repo.id.clone(),
        preparation_id: op.id,
        inputs: Some(v1::TaskExecutionInputs {
            repository: spec.repository,
            source_ref: spec.source_ref,
            source_commit: commit,
            lock_digest: op.frozen.lock_digest,
            runtime_image: op.evidence.candidate_image,
            max_seconds: 1200,
            max_tokens: 10240,
            upstream_selections: vec![],
        }),
    };
    Ok(Reviewed {
        preview,
        repo,
        source,
    })
}
fn provider(reason: &'static str) -> Status {
    Status::failed_precondition(reason)
}
pub(super) async fn review(
    store: &WorkflowStore,
    request: Request<v1::ReviewTaskRunRequest>,
) -> Result<Response<v1::ReviewTaskRunResponse>, Status> {
    let c = RequestContext::new(&request);
    let r = request.into_inner();
    let task = v1::GetTaskRequest {
        workspace_id: r.workspace_id,
        project_id: r.project_id,
        conversation_id: r.conversation_id,
        task_id: r.task_id,
    };
    Ok(c.response(resolve(store, &task, &c).await?.preview))
}
pub(super) async fn start(
    store: &WorkflowStore,
    request: Request<v1::StartReviewedTaskRequest>,
) -> Result<Response<v1::StartReviewedTaskResponse>, Status> {
    let c = RequestContext::new(&request);
    let req = request.into_inner();
    let task = req
        .task
        .ok_or_else(|| Status::invalid_argument("Task required."))?;
    let expected = req
        .review
        .ok_or_else(|| Status::invalid_argument("Reviewed inputs required."))?;
    let s = plans::scope(&task.workspace_id, &task.project_id, &task.conversation_id);
    let reviewed = resolve(store, &task, &c).await?;
    if reviewed.preview != expected {
        return Err(Status::failed_precondition(
            "Task inputs changed. Review the current commit and runtime.",
        ));
    }
    let i = expected
        .inputs
        .ok_or_else(|| Status::invalid_argument("Input review required."))?;
    let inputs = ExecutionInputs {
        repository: i.repository,
        source_ref: i.source_ref,
        source_commit: i.source_commit,
        lock_digest: i.lock_digest,
        runtime_image: i.runtime_image,
        max_seconds: i.max_seconds,
        max_tokens: i.max_tokens,
        upstream_selections: vec![],
    };
    let prep = store
        .prepare_task_execution(s, &req.idempotency_key, &task.task_id, &inputs)
        .await
        .map_err(|e| c.store(&e))?;
    if !prep.attempt_id.is_empty() {
        match store.get_task_run(s, &task.task_id, &prep.attempt_id).await {
            Err(ayni_orchestrator_workflow_postgres::StoreError::NotFound) => {
                let repo = &reviewed.repo;
                let token = super::installation_read_token(
                    &reviewed.source,
                    repo.installation_id,
                    repo.provider_repository_id,
                )
                .await
                .map_err(provider)?;
                let bytes =
                    pack::snapshot(&inputs.repository, &inputs.source_commit, &token).await?;
                store
                    .start_task_execution(
                        s,
                        &task.task_id,
                        &prep.attempt_id,
                        &format!("start-{}", prep.attempt_id),
                        &bytes,
                    )
                    .await
                    .map_err(|e| c.store(&e))?;
            }
            Err(e) => return Err(c.store(&e)),
            Ok(_) => (),
        }
    }
    Ok(c.response(v1::StartReviewedTaskResponse {
        preparation: Some(plans::preparation(prep)),
    }))
}
