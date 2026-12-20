use super::{Authority, worker_uid};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use ayni_orchestrator_events::task_execution::{TaskFile, WorkerRequest, digest};
use ayni_orchestrator_providers::{
    coding,
    responses::{ResponseEvidence, ResponsesClient},
};
use std::time::Duration;

pub(super) async fn dispatch(
    State(s): State<Authority>,
    Path((attempt, generation)): Path<(String, u64)>,
    headers: HeaderMap,
    Json(files): Json<Vec<TaskFile>>,
) -> Result<Json<ResponseEvidence>, StatusCode> {
    let uid = worker_uid(&s, &attempt, generation, &headers)?;
    let (command, key) = s
        .store
        .task_provider_inputs(&attempt, generation, uid)
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    let mut paths = std::collections::BTreeSet::new();
    if files.len() > 64
        || files.iter().map(|f| f.content.len()).sum::<usize>() > 128 * 1024
        || files.iter().any(|f| {
            !command.can_read(&f.path) || !paths.insert(&f.path) || f.content.contains('\0')
        })
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let request = coding::prepare(
        &command.model,
        &command.instructions,
        &command.coding_context(&files),
        command.max_input_tokens,
        command.max_output_tokens,
        u64::from(command.max_tokens),
    )
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    let request_digest = digest(&request.bytes);
    if headers
        .get("x-task-request-digest")
        .and_then(|v| v.to_str().ok())
        != Some(&request_digest)
    {
        return Err(StatusCode::CONFLICT);
    }
    let client = ResponsesClient::for_provider("openai", key.trim(), "https://api.openai.com/v1")
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let permit = s
        .store
        .task_worker(
            &attempt,
            generation,
            uid,
            &WorkerRequest::Sending { request_digest },
        )
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    if !permit.authorized {
        return Err(StatusCode::CONFLICT);
    }
    // The durable sending transition precedes this one external call. A lost
    // response leaves the original attempt uncertain, including on client retry.
    let response = tokio::time::timeout(
        Duration::from_secs(u64::from(command.max_seconds)),
        client.send(&attempt, &request.bytes),
    )
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
    Ok(Json(response))
}
