//! Repository-bound publication authority cannot be used by coding workers.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use ayni_orchestrator_events::task_publication::{
    AppBinding, PublicationRun, PublicationSupervisorRequest, PublicationWorkerRequest,
    PublicationWorkerResponse, targets,
};
use ayni_orchestrator_observability::{
    TraceContext,
    workflow::{Workflow, finish},
};
use ayni_orchestrator_workflow_postgres::WorkflowStore;
use sha2::{Digest as _, Sha256};
use std::{io, sync::Arc};
use subtle::ConstantTimeEq as _;
use tracing::Instrument as _;
#[derive(Clone)]
struct Authority {
    store: WorkflowStore,
    token: Arc<str>,
    routes: Arc<[Route]>,
}

struct Route {
    workspace: String,
    repository: String,
    app: Option<AppBinding>,
}

fn routes() -> io::Result<Vec<Route>> {
    if std::env::var("ORCHESTRATOR_PUBLICATION_FIXTURE_ENABLED").as_deref() == Ok("true") {
        let workspace = std::env::var("ORCHESTRATOR_PUBLICATION_WORKSPACE_ID")
            .map_err(|_| io::Error::other("missing fixture workspace"))?;
        uuid::Uuid::parse_str(&workspace).map_err(|_| io::Error::other("invalid workspace"))?;
        return Ok(vec![Route {
            workspace,
            repository: "https://github.com/fixture/repo.git".into(),
            app: None,
        }]);
    }
    let raw = std::env::var("ORCHESTRATOR_PUBLICATION_TARGETS")
        .map_err(|_| io::Error::other("missing publication targets"))?;
    Ok(targets(&raw)?
        .into_iter()
        .map(|app| Route {
            workspace: app.workspace_id.clone(),
            repository: app.repository.clone(),
            app: Some(app),
        })
        .collect())
}

pub(crate) fn target_for(workspace: &str, repository: &str, id: &str) -> Option<AppBinding> {
    std::env::var_os("ORCHESTRATOR_PUBLICATION_AUTHORITY_TOKEN_PATH")?;
    routes()
        .ok()?
        .into_iter()
        .filter_map(|route| route.app)
        .find(|app| app.matches(workspace, repository, id))
}

pub(crate) fn configured_for(workspace: &str, repository: &str, id: &str) -> bool {
    target_for(workspace, repository, id).is_some()
}

impl Authority {
    fn route(&self, headers: &HeaderMap) -> Result<&Route, StatusCode> {
        authorized(headers, &self.token)?;
        let workspace = headers
            .get("x-publication-workspace")
            .and_then(|h| h.to_str().ok());
        let catalog = headers
            .get("x-publication-catalog")
            .and_then(|h| h.to_str().ok());
        self.routes
            .iter()
            .find(|r| {
                Some(r.workspace.as_str()) == workspace
                    && r.app.as_ref().map(|a| a.catalog_repository_id.as_str()) == catalog
            })
            .ok_or(StatusCode::FORBIDDEN)
    }
}

/// Install publication only when a separate configured credential and binding exist.
/// # Errors
/// Rejects incomplete configuration or invalid repository identity.
pub fn router(store: WorkflowStore) -> Result<Router, io::Error> {
    let path = match std::env::var("ORCHESTRATOR_PUBLICATION_AUTHORITY_TOKEN_PATH") {
        Ok(v) => v,
        Err(std::env::VarError::NotPresent) => return Ok(Router::new()),
        Err(_) => return Err(io::Error::other("publication configuration invalid")),
    };
    let token = std::fs::read_to_string(path)?;
    let token = token.trim();
    if !(32..=256).contains(&token.len()) {
        return Err(io::Error::other("publication authority invalid"));
    }
    let routes = routes()?;
    Ok(Router::new()
        .route(
            "/v1/publication-worker/{publication}/{generation}/github",
            post(github_access),
        )
        .route("/v1/publication-supervisor", post(poll))
        .route(
            "/v1/publication-worker/{publication}/{generation}",
            post(worker),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(Authority {
            store: store.with_catalog_publisher(target_for),
            routes: Arc::from(routes),
            token: Arc::from(token),
        }))
}
fn authorized(headers: &HeaderMap, token: &str) -> Result<(), StatusCode> {
    let value = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if bool::from(Sha256::digest(value.as_bytes()).ct_eq(&Sha256::digest(token.as_bytes()))) {
        Ok(())
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}
async fn poll(
    State(s): State<Authority>,
    headers: HeaderMap,
    Json(request): Json<PublicationSupervisorRequest>,
) -> Result<Json<Option<PublicationRun>>, StatusCode> {
    let route = s.route(&headers)?;
    let run = s
        .store
        .publication_supervisor(&route.workspace, &route.repository, &request)
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    if run.as_ref().is_some_and(|run| run.command.app != route.app) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Json(run))
}
async fn worker(
    State(s): State<Authority>,
    Path((id, generation)): Path<(String, u64)>,
    headers: HeaderMap,
    Json(request): Json<PublicationWorkerRequest>,
) -> Result<Json<PublicationWorkerResponse>, StatusCode> {
    let route = s.route(&headers)?;
    let uid = headers
        .get("x-publication-pod-uid")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let diagnostic = headers
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
        .and_then(|parent| TraceContext::parse(parent, None));
    let span = Workflow {
        workspace_id: route.workspace.clone(),
        event_id: id.clone(),
        generation,
        ..Workflow::default()
    }
    .span_with_context("task.publication.accept", diagnostic.as_ref(), false);
    let started = std::time::Instant::now();
    let result = s
        .store
        .publication_worker(
            (&route.workspace, &route.repository),
            &id,
            generation,
            uid,
            &request,
        )
        .instrument(span.clone())
        .await;
    ayni_orchestrator_workflow_postgres::metrics::observe(
        "workflow_publication_authority_seconds",
        started.elapsed(),
    );
    ayni_orchestrator_workflow_postgres::metrics::increment(if result.is_ok() {
        "workflow_publication_authority_requests_total"
    } else {
        "workflow_publication_authority_failures_total"
    });
    finish(&span, result.is_ok());
    result.map(Json).map_err(|_| StatusCode::CONFLICT)
}
async fn github_access(
    State(s): State<Authority>,
    Path((id, generation)): Path<(String, u64)>,
    headers: HeaderMap,
) -> Result<([(axum::http::HeaderName, &'static str); 1], String), StatusCode> {
    let route = s.route(&headers)?;
    let app = route.app.as_ref().ok_or(StatusCode::FORBIDDEN)?;
    let catalog = &app.catalog_repository_id;
    let uid = headers
        .get("x-publication-pod-uid")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let access = s
        .store
        .publication_worker(
            (&route.workspace, &route.repository),
            &id,
            generation,
            uid,
            &PublicationWorkerRequest::Input,
        )
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    let command = access.command.as_ref().ok_or(StatusCode::CONFLICT)?;
    if !access.authorized || command.app.as_ref() != Some(app) {
        return Err(StatusCode::CONFLICT);
    }
    let (repo, revision) = s
        .store
        .publication_repository(
            &route.workspace,
            &command.project_id,
            catalog,
            &route.repository,
        )
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let credential = s
        .store
        .repository_source(&repo.connection_id, revision)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let publish = access
        .run
        .as_ref()
        .is_some_and(|run| matches!(run.state.as_str(), "claimed" | "prepared"));
    let access = crate::workflow::signing_pull_access(&credential, &repo, publish)
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let token = access.token.ok_or(StatusCode::FORBIDDEN)?;
    Ok((
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        token.to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn other_capabilities_cannot_publish() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            "Bearer task-worker-token"
                .parse()
                .unwrap_or_else(|_| panic!("fixture")),
        );
        assert!(authorized(&headers, "publication-authority-token").is_err());
    }
}
