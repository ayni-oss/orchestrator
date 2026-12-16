//! Repository-bound publication authority cannot be used by coding workers.
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use ayni_orchestrator_events::task_publication::{
    PublicationRun, PublicationSupervisorRequest, PublicationWorkerRequest,
    PublicationWorkerResponse, github_repository,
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
    workspace: Arc<str>,
    repository: Arc<str>,
    catalog_id: Option<String>,
}

struct Binding {
    workspace: String,
    repository: String,
    catalog_id: Option<String>,
}

impl Binding {
    fn from_environment() -> io::Result<Self> {
        let workspace = std::env::var("ORCHESTRATOR_PUBLICATION_WORKSPACE_ID")
            .map_err(|_| io::Error::other("publication workspace missing"))?;
        uuid::Uuid::parse_str(&workspace)
            .map_err(|_| io::Error::other("publication workspace invalid"))?;
        let repository = std::env::var("ORCHESTRATOR_PUBLICATION_REPOSITORY")
            .ok()
            .and_then(|s| github_repository(&s))
            .ok_or_else(|| io::Error::other("publication repository invalid"))?;
        let catalog_id = std::env::var("ORCHESTRATOR_PUBLICATION_CATALOG_REPOSITORY").ok();
        if let Some(id) = &catalog_id {
            uuid::Uuid::parse_str(id)
                .map_err(|_| io::Error::other("invalid publication catalog ID"))?;
        }
        Ok(Self {
            workspace,
            repository,
            catalog_id,
        })
    }

    fn matches(&self, workspace: &str, repository: &str, id: &str) -> bool {
        self.workspace == workspace
            && self.repository == repository
            && self.catalog_id.as_deref().is_none_or(|bound| bound == id)
    }
}

/// Check the destination enabled at server startup without opening any credential.
pub(crate) fn configured_for(workspace: &str, repository: &str, id: &str) -> bool {
    std::env::var_os("ORCHESTRATOR_PUBLICATION_AUTHORITY_TOKEN_PATH").is_some()
        && Binding::from_environment().is_ok_and(|b| b.matches(workspace, repository, id))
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
    let Binding {
        workspace,
        repository,
        catalog_id,
    } = Binding::from_environment()?;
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
            store,
            catalog_id,
            token: Arc::from(token),
            workspace: Arc::from(workspace),
            repository: Arc::from(repository),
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
    authorized(&headers, &s.token)?;
    s.store
        .publication_supervisor(&s.workspace, &s.repository, &request)
        .await
        .map(Json)
        .map_err(|_| StatusCode::CONFLICT)
}
async fn worker(
    State(s): State<Authority>,
    Path((id, generation)): Path<(String, u64)>,
    headers: HeaderMap,
    Json(request): Json<PublicationWorkerRequest>,
) -> Result<Json<PublicationWorkerResponse>, StatusCode> {
    authorized(&headers, &s.token)?;
    let uid = headers
        .get("x-publication-pod-uid")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let diagnostic = headers
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
        .and_then(|parent| TraceContext::parse(parent, None));
    let span = Workflow {
        workspace_id: s.workspace.to_string(),
        event_id: id.clone(),
        generation,
        ..Workflow::default()
    }
    .span_with_context("task.publication.accept", diagnostic.as_ref(), false);
    let started = std::time::Instant::now();
    let result = s
        .store
        .publication_worker(
            (&s.workspace, &s.repository),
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
    authorized(&headers, &s.token)?;
    let catalog = s.catalog_id.as_deref().ok_or(StatusCode::FORBIDDEN)?;
    let uid = headers
        .get("x-publication-pod-uid")
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let access = s
        .store
        .publication_worker(
            (&s.workspace, &s.repository),
            &id,
            generation,
            uid,
            &PublicationWorkerRequest::Input,
        )
        .await
        .map_err(|_| StatusCode::CONFLICT)?;
    let command = access.command.as_ref().ok_or(StatusCode::CONFLICT)?;
    if !access.authorized {
        return Err(StatusCode::CONFLICT);
    }
    let (repo, revision) = s
        .store
        .publication_repository(&s.workspace, &command.project_id, catalog, &s.repository)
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
    fn readiness_requires_the_configured_publication_destination() {
        let mut binding = Binding {
            workspace: "workspace".into(),
            repository: "https://github.com/fixture/project.git".into(),
            catalog_id: Some("selected".into()),
        };
        let url = &binding.repository;
        assert!(binding.matches("workspace", url, "selected"));
        assert!(!binding.matches("other", url, "selected"));
        assert!(!binding.matches(
            "workspace",
            "https://github.com/fixture/other.git",
            "selected"
        ));
        assert!(!binding.matches("workspace", url, "other"));
        binding.catalog_id = None;
        assert!(binding.matches("workspace", url, "selected"));
    }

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
