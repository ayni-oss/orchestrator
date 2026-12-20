//! Local contributor gateway. It owns no workflow state or execution authority.
mod debug;
mod security;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    middleware,
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use ayni_orchestrator_api::v1::{
    self, project_conversation_service_client::ProjectConversationServiceClient,
    project_service_client::ProjectServiceClient,
};
use futures_util::{Stream, StreamExt as _};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{convert::Infallible, io, net::SocketAddr, pin::Pin, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use tonic::{
    Code, Status,
    transport::{Channel, Endpoint},
};

#[derive(Clone)]
pub struct Gateway {
    channel: Channel,
    authority: String,
    watches: Arc<Semaphore>,
    requests: Arc<Semaphore>,
}

impl Gateway {
    /// Construct a loopback-only gateway connected to a forwarded loopback API.
    ///
    /// # Errors
    /// Rejects non-loopback listeners/endpoints and malformed addresses.
    pub fn new(address: SocketAddr, endpoint: SocketAddr) -> Result<Self, io::Error> {
        if !address.ip().is_loopback() || !endpoint.ip().is_loopback() {
            return Err(io::Error::other("gateway and upstream must use loopback"));
        }
        let channel = Endpoint::from_shared(format!("http://{endpoint}"))
            .map_err(io::Error::other)?
            .connect_timeout(Duration::from_secs(3))
            .connect_lazy();
        Ok(Self {
            channel,
            authority: address.to_string(),
            watches: Arc::new(Semaphore::new(8)),
            requests: Arc::new(Semaphore::new(32)),
        })
    }

    fn runtime_preparation(
        &self,
    ) -> v1::runtime_preparation_service_client::RuntimePreparationServiceClient<Channel> {
        v1::runtime_preparation_service_client::RuntimePreparationServiceClient::new(
            self.channel.clone(),
        )
    }
    fn repositories(&self) -> v1::repository_service_client::RepositoryServiceClient<Channel> {
        v1::repository_service_client::RepositoryServiceClient::new(self.channel.clone())
            .max_decoding_message_size(3 * 1024 * 1024)
    }

    fn connections(&self) -> v1::connection_service_client::ConnectionServiceClient<Channel> {
        v1::connection_service_client::ConnectionServiceClient::new(self.channel.clone())
    }

    fn projects(&self) -> ProjectServiceClient<Channel> {
        ProjectServiceClient::new(self.channel.clone()).max_decoding_message_size(3 * 1024 * 1024)
    }

    fn conversations(&self) -> ProjectConversationServiceClient<Channel> {
        ProjectConversationServiceClient::new(self.channel.clone())
            .max_decoding_message_size(3 * 1024 * 1024)
    }
}

/// Serve the explicitly allowlisted canonical API adapter without UI assets.
pub fn router(gateway: Gateway) -> Router {
    routes(gateway, None)
}

/// Serve development-controller status through the same guarded loopback gateway.
pub fn development_router(gateway: Gateway, status: std::path::PathBuf) -> Router {
    routes(gateway, Some(status))
}

fn routes(gateway: Gateway, status: Option<std::path::PathBuf>) -> Router {
    let dev = Router::new();
    let dev = if let Some(path) = status {
        dev.route(
            "/__dev/status",
            get(move || {
                let path = path.clone();
                async move {
                    tokio::task::spawn_blocking(move || {
                        let bytes =
                            std::fs::read(&path).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                        let mut status = serde_json::from_slice::<Value>(&bytes)
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                        if let Some(parent) = path.parent()
                            && let Ok(gateway) =
                                std::fs::read_to_string(parent.join("gateway-status.txt"))
                        {
                            status["gateway"] = gateway.into();
                        }
                        Ok::<_, StatusCode>(Json(status))
                    })
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                }
            }),
        )
    } else {
        dev
    };
    Router::new()
        .merge(dev)
        .route("/api/{method}", post(rpc))
        .route("/watch", get(watch))
        .route("/debug/logs/stream", get(debug::watch))
        .route("/debug/logs/download", get(debug::download))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(
            gateway.clone(),
            security::guard,
        ))
        .with_state(gateway)
}

macro_rules! forward {
    ($body:expr, $client:expr, $method:ident, $request:ty) => {
        forward!($body, $client, $method, $request, 10)
    };
    ($body:expr, $client:expr, $method:ident, $request:ty, $timeout:literal) => {{
        let value: $request = decode($body)?;
        let mut request = tonic::Request::new(value);
        request.set_timeout(Duration::from_secs($timeout));
        let response =
            tokio::time::timeout(Duration::from_secs($timeout + 2), $client.$method(request))
                .await
                .map_err(|_| {
                    ApiError::from(Status::deadline_exceeded("workflow request timed out"))
                })??;
        encode(response.into_inner()).map(Json)
    }};
}

async fn rpc(
    State(gateway): State<Gateway>,
    Path(method): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let _permit = gateway
        .requests
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::from(Status::resource_exhausted("gateway request limit")))?;
    match method.as_str() {
        "GetDebugCapabilities" => forward!(
            body,
            v1::debug_logs_service_client::DebugLogsServiceClient::new(gateway.channel.clone()),
            get_debug_capabilities,
            v1::GetDebugCapabilitiesRequest
        ),
        "ListLogSources" => forward!(
            body,
            v1::debug_logs_service_client::DebugLogsServiceClient::new(gateway.channel.clone()),
            list_log_sources,
            v1::ListLogSourcesRequest
        ),
        "ReadLogs" => forward!(
            body,
            v1::debug_logs_service_client::DebugLogsServiceClient::new(gateway.channel.clone()),
            read_logs,
            v1::ReadLogsRequest
        ),
        "SaveProviderConnection" => forward!(
            body,
            gateway.connections(),
            save_provider_connection,
            v1::SaveProviderConnectionRequest
        ),
        "ValidateProviderConnection" => forward!(
            body,
            gateway.connections(),
            validate_provider_connection,
            v1::ValidateProviderConnectionRequest
        ),
        "SaveGithubConnection" => forward!(
            body,
            gateway.connections(),
            save_github_connection,
            v1::SaveGithubConnectionRequest
        ),
        "SetConnectionEnabled" => forward!(
            body,
            gateway.connections(),
            set_connection_enabled,
            v1::SetConnectionEnabledRequest
        ),
        "ValidateGithubConnection" => forward!(
            body,
            gateway.connections(),
            validate_github_connection,
            v1::ValidateGithubConnectionRequest
        ),
        "GetConnection" => forward!(
            body,
            gateway.connections(),
            get_connection,
            v1::GetConnectionRequest
        ),
        "CheckConnection" => forward!(
            body,
            gateway.connections(),
            check_connection,
            v1::CheckConnectionRequest
        ),
        "DeleteConnection" => forward!(
            body,
            gateway.connections(),
            delete_connection,
            v1::DeleteConnectionRequest
        ),
        "GetConnectionOperation" => forward!(
            body,
            gateway.connections(),
            get_connection_operation,
            v1::GetConnectionOperationRequest
        ),
        "ListConnections" => forward!(
            body,
            gateway.connections(),
            list_connections,
            v1::ListConnectionsRequest
        ),
        "ListConnectionOperations" => forward!(
            body,
            gateway.connections(),
            list_connection_operations,
            v1::ListConnectionOperationsRequest
        ),
        _ => conversation_rpc(&gateway, &method, body).await,
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "the conversation RPC allowlist is kept together for auditability"
)]
async fn conversation_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "CreatePlan" => forward!(
            body,
            gateway.conversations(),
            create_plan,
            v1::CreatePlanRequest
        ),
        "RevisePlan" => forward!(
            body,
            gateway.conversations(),
            revise_plan,
            v1::RevisePlanRequest
        ),
        "GetPlanVersion" => forward!(
            body,
            gateway.conversations(),
            get_plan_version,
            v1::GetPlanVersionRequest
        ),
        "ListPlans" => forward!(
            body,
            gateway.conversations(),
            list_plans,
            v1::ListPlansRequest
        ),
        "ListPlanVersions" => forward!(
            body,
            gateway.conversations(),
            list_plan_versions,
            v1::ListPlanVersionsRequest
        ),
        "ListConversationSessions" => forward!(
            body,
            gateway.conversations(),
            list_conversation_sessions,
            v1::ListConversationSessionsRequest
        ),
        "ReplaceConversationSession" => forward!(
            body,
            gateway.conversations(),
            replace_conversation_session,
            v1::ReplaceConversationSessionRequest
        ),
        "CreateConversation" => forward!(
            body,
            gateway.conversations(),
            create_conversation,
            v1::CreateConversationRequest
        ),
        "ListConversations" => forward!(
            body,
            gateway.conversations(),
            list_conversations,
            v1::ListConversationsRequest
        ),
        "ListProviderCalls" => forward!(
            body,
            gateway.conversations(),
            list_provider_calls,
            v1::ListProviderCallsRequest
        ),
        "AcknowledgeProviderUncertainty" => forward!(
            body,
            gateway.conversations(),
            acknowledge_provider_uncertainty,
            v1::AcknowledgeProviderUncertaintyRequest
        ),
        "CancelTurn" => forward!(
            body,
            gateway.conversations(),
            cancel_turn,
            v1::CancelTurnRequest
        ),
        "GetOutcomeAssessmentStatus" => forward!(
            body,
            gateway.conversations(),
            get_outcome_assessment_status,
            v1::GetOutcomeAssessmentStatusRequest
        ),
        "AuthorizeOutcomeAssessments" => forward!(
            body,
            gateway.conversations(),
            authorize_outcome_assessments,
            v1::AuthorizeOutcomeAssessmentsRequest
        ),
        "SendMessage" => forward!(
            body,
            gateway.conversations(),
            send_message,
            v1::SendMessageRequest
        ),
        "GetConversationSnapshot" => forward!(
            body,
            gateway.conversations(),
            get_conversation_snapshot,
            v1::GetConversationSnapshotRequest
        ),
        "ListExecutionProgress" => forward!(
            body,
            gateway.conversations(),
            list_execution_progress,
            v1::ListExecutionProgressRequest
        ),
        "ListExecutionTimeline" => forward!(
            body,
            gateway.conversations(),
            list_execution_timeline,
            v1::ListExecutionTimelineRequest
        ),
        "ListConversationHistory" => forward!(
            body,
            gateway.conversations(),
            list_conversation_history,
            v1::ListConversationHistoryRequest
        ),
        _ => task_rpc(gateway, method, body).await,
    }
}

async fn publication_preview(gateway: &Gateway, body: Value) -> Result<Json<Value>, ApiError> {
    let selected: v1::GetTaskAttemptRequest = decode(body)?;
    let preview = tokio::time::timeout(
        Duration::from_secs(12),
        crate::publication_review::review(
            &mut gateway.conversations(),
            selected,
            &uuid::Uuid::now_v7().to_string(),
        ),
    )
    .await
    .map_err(|_| ApiError::from(Status::deadline_exceeded("publication review timed out")))??;
    encode(preview).map(Json)
}
// Task controls share the same request limits and canonical authority as plans.
async fn task_rpc(gateway: &Gateway, method: &str, body: Value) -> Result<Json<Value>, ApiError> {
    match method {
        "ConfirmTaskRecovery" => forward!(
            body,
            gateway.conversations(),
            confirm_task_recovery,
            v1::ConfirmTaskRecoveryRequest
        ),
        "RecordTaskRecovery" => forward!(
            body,
            gateway.conversations(),
            record_task_recovery,
            v1::RecordTaskRecoveryRequest
        ),
        "ListTaskRecovery" => forward!(
            body,
            gateway.conversations(),
            list_task_recovery,
            v1::ListTaskRecoveryRequest
        ),
        "ListTaskFeedback" => forward!(
            body,
            gateway.conversations(),
            list_task_feedback,
            v1::ListTaskFeedbackRequest
        ),
        "ReviewTaskPublication" => publication_preview(gateway, body).await,
        "StartTaskPublication" => forward!(
            body,
            gateway.conversations(),
            start_task_publication,
            v1::StartTaskPublicationRequest
        ),
        "CancelTaskPublication" => forward!(
            body,
            gateway.conversations(),
            cancel_task_publication,
            v1::CancelTaskPublicationRequest
        ),
        "ValidatePlanVersion" => forward!(
            body,
            gateway.conversations(),
            validate_plan_version,
            v1::ValidatePlanVersionRequest
        ),
        "ApprovePlan" => forward!(
            body,
            gateway.conversations(),
            approve_plan,
            v1::ApprovePlanRequest
        ),
        "GetPlanApproval" => forward!(
            body,
            gateway.conversations(),
            get_plan_approval,
            v1::GetPlanApprovalRequest
        ),
        "ListTasks" => forward!(
            body,
            gateway.conversations(),
            list_tasks,
            v1::ListTasksRequest
        ),
        "ReviewTaskRun" => forward!(
            body,
            gateway.conversations(),
            review_task_run,
            v1::ReviewTaskRunRequest,
            40
        ),
        "StartReviewedTask" => forward!(
            body,
            gateway.conversations(),
            start_reviewed_task,
            v1::StartReviewedTaskRequest,
            60
        ),
        _ => evidence_rpc(gateway, method, body).await,
    }
}

async fn evidence_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "GetCandidateEvidence" => forward!(
            body,
            gateway.conversations(),
            get_candidate_evidence,
            v1::GetCandidateEvidenceRequest
        ),
        "RecordCandidateDecision" => forward!(
            body,
            gateway.conversations(),
            record_candidate_decision,
            v1::RecordCandidateDecisionRequest
        ),
        "ListTaskSteps" => forward!(
            body,
            gateway.conversations(),
            list_task_steps,
            v1::ListTaskStepsRequest
        ),
        "GetTaskAttempt" => forward!(
            body,
            gateway.conversations(),
            get_task_attempt,
            v1::GetTaskAttemptRequest
        ),
        "CancelTaskExecution" => forward!(
            body,
            gateway.conversations(),
            cancel_task_execution,
            v1::CancelTaskExecutionRequest
        ),
        "GetTaskExecution" => forward!(
            body,
            gateway.conversations(),
            get_task_execution,
            v1::GetTaskExecutionRequest
        ),
        "GetTask" => forward!(body, gateway.conversations(), get_task, v1::GetTaskRequest),
        _ => project_rpc(gateway, method, body).await,
    }
}

type EventStream = Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;

async fn project_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "RenameWorkspace" => forward!(
            body,
            gateway.projects(),
            rename_workspace,
            v1::RenameWorkspaceRequest
        ),
        "RenameProject" => forward!(
            body,
            gateway.projects(),
            rename_project,
            v1::RenameProjectRequest
        ),
        "SetProjectGoal" => forward!(
            body,
            gateway.projects(),
            set_project_goal,
            v1::SetProjectGoalRequest
        ),
        "CreateWorkspace" => forward!(
            body,
            gateway.projects(),
            create_workspace,
            v1::CreateWorkspaceRequest
        ),
        "CreateProject" => forward!(
            body,
            gateway.projects(),
            create_project,
            v1::CreateProjectRequest
        ),
        "ListWorkspaces" => forward!(
            body,
            gateway.projects(),
            list_workspaces,
            v1::ListWorkspacesRequest
        ),
        "ListProjects" => forward!(
            body,
            gateway.projects(),
            list_projects,
            v1::ListProjectsRequest
        ),
        "GetAgentConfiguration" => forward!(
            body,
            gateway.projects(),
            get_agent_configuration,
            v1::GetAgentConfigurationRequest
        ),
        "UpdateAgentConfiguration" => forward!(
            body,
            gateway.projects(),
            update_agent_configuration,
            v1::UpdateAgentConfigurationRequest
        ),
        "GetTurnContextInputs" => forward!(
            body,
            gateway.projects(),
            get_turn_context_inputs,
            v1::GetTurnContextInputsRequest
        ),
        "GetTurnInputs" => forward!(
            body,
            gateway.projects(),
            get_turn_inputs,
            v1::GetTurnInputsRequest
        ),
        _ => repository_rpc(gateway, method, body).await,
    }
}

async fn repository_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "ListRepositoryBranches" => forward!(
            body,
            gateway.repositories(),
            list_repository_branches,
            v1::ListRepositoryBranchesRequest
        ),
        "ResolveRepositoryDefaultCommit" => forward!(
            body,
            gateway.repositories(),
            resolve_repository_default_commit,
            v1::ResolveRepositoryDefaultCommitRequest
        ),
        "InspectRepository" => forward!(
            body,
            gateway.repositories(),
            inspect_repository,
            v1::InspectRepositoryRequest
        ),
        "GetRepositoryInspection" => forward!(
            body,
            gateway.repositories(),
            get_repository_inspection,
            v1::GetRepositoryInspectionRequest
        ),
        "ListRepositoryInspections" => forward!(
            body,
            gateway.repositories(),
            list_repository_inspections,
            v1::ListRepositoryInspectionsRequest
        ),
        "ListGithubInstallations" => forward!(
            body,
            gateway.repositories(),
            list_github_installations,
            v1::ListGithubInstallationsRequest
        ),
        "ListGithubRepositories" => forward!(
            body,
            gateway.repositories(),
            list_github_repositories,
            v1::ListGithubRepositoriesRequest
        ),
        "ConnectRepository" => forward!(
            body,
            gateway.repositories(),
            connect_repository,
            v1::ConnectRepositoryRequest
        ),
        "GetRepositoryOperation" => forward!(
            body,
            gateway.repositories(),
            get_repository_operation,
            v1::GetRepositoryOperationRequest
        ),
        "ListRepositoryOperations" => forward!(
            body,
            gateway.repositories(),
            list_repository_operations,
            v1::ListRepositoryOperationsRequest
        ),
        "ListRepositories" => forward!(
            body,
            gateway.repositories(),
            list_repositories,
            v1::ListRepositoriesRequest
        ),
        "ListWorkspaceRepositories" => forward!(
            body,
            gateway.repositories(),
            list_workspace_repositories,
            v1::ListWorkspaceRepositoriesRequest
        ),
        "SetWorkspaceRepository" => forward!(
            body,
            gateway.repositories(),
            set_workspace_repository,
            v1::SetWorkspaceRepositoryRequest
        ),
        "AssociateProjectRepository" => forward!(
            body,
            gateway.repositories(),
            associate_project_repository,
            v1::AssociateProjectRepositoryRequest
        ),
        "ListProjectRepositories" => forward!(
            body,
            gateway.repositories(),
            list_project_repositories,
            v1::ListProjectRepositoriesRequest
        ),
        _ => workflow_read_rpc(gateway, method, body).await,
    }
}

async fn workflow_read_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "GetPlanRun" => forward!(
            body,
            gateway.conversations(),
            get_plan_run,
            v1::GetPlanRunRequest
        ),
        "GetProjectExecutionSnapshot" => forward!(
            body,
            gateway.conversations(),
            get_project_execution_snapshot,
            v1::GetProjectExecutionSnapshotRequest
        ),
        "GetRepositoryReadiness" => forward!(
            body,
            gateway.repositories(),
            get_repository_readiness,
            v1::GetRepositoryReadinessRequest
        ),
        _ => runtime_preparation_rpc(gateway, method, body).await,
    }
}

async fn runtime_preparation_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "StartRepositoryRuntime" => forward!(
            body,
            gateway.runtime_preparation(),
            start_repository_runtime,
            v1::StartRepositoryRuntimeRequest
        ),
        "GetRuntimeProfile" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_profile,
            v1::GetRuntimeProfileRequest
        ),
        "GetRepositoryRuntime" => forward!(
            body,
            gateway.runtime_preparation(),
            get_repository_runtime,
            v1::GetRepositoryRuntimeRequest
        ),
        "GetRuntimeSigningPullRequest" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_signing_pull_request,
            v1::GetRuntimeSigningPullRequestRequest,
            55
        ),
        "OpenRuntimeSigningPullRequest" => forward!(
            body,
            gateway.runtime_preparation(),
            open_runtime_signing_pull_request,
            v1::OpenRuntimeSigningPullRequestRequest,
            105
        ),
        "GetRepositoryRuntimeReceipt" => forward!(
            body,
            gateway.runtime_preparation(),
            get_repository_runtime_receipt,
            v1::GetRepositoryRuntimeReceiptRequest
        ),
        "StartRuntimePreparation" => forward!(
            body,
            gateway.runtime_preparation(),
            start_runtime_preparation,
            v1::StartRuntimePreparationRequest
        ),
        "GetRuntimePreparation" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_preparation,
            v1::GetRuntimePreparationRequest
        ),
        "ListRuntimePreparations" => forward!(
            body,
            gateway.runtime_preparation(),
            list_runtime_preparations,
            v1::ListRuntimePreparationsRequest
        ),
        "GetRuntimePreparationReceipt" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_preparation_receipt,
            v1::GetRuntimePreparationReceiptRequest
        ),
        "CancelRuntimePreparation" => forward!(
            body,
            gateway.runtime_preparation(),
            cancel_runtime_preparation,
            v1::CancelRuntimePreparationRequest
        ),
        "RetryRuntimePreparation" => forward!(
            body,
            gateway.runtime_preparation(),
            retry_runtime_preparation,
            v1::RetryRuntimePreparationRequest
        ),
        _ => runtime_signer_rpc(gateway, method, body).await,
    }
}

async fn runtime_signer_rpc(
    gateway: &Gateway,
    method: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    match method {
        "ProvisionRuntimeSigner" => forward!(
            body,
            gateway.runtime_preparation(),
            provision_runtime_signer,
            v1::ProvisionRuntimeSignerRequest
        ),
        "RecoverRuntimeSignerProvisioning" => forward!(
            body,
            gateway.runtime_preparation(),
            recover_runtime_signer_provisioning,
            v1::RecoverRuntimeSignerProvisioningRequest
        ),
        "SaveRuntimeSigner" => forward!(
            body,
            gateway.runtime_preparation(),
            save_runtime_signer,
            v1::SaveRuntimeSignerRequest
        ),
        "SetRuntimeSignerEnabled" => forward!(
            body,
            gateway.runtime_preparation(),
            set_runtime_signer_enabled,
            v1::SetRuntimeSignerEnabledRequest
        ),
        "GetRuntimeSigner" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_signer,
            v1::GetRuntimeSignerRequest
        ),
        "DeleteRuntimeSigner" => forward!(
            body,
            gateway.runtime_preparation(),
            delete_runtime_signer,
            v1::DeleteRuntimeSignerRequest
        ),
        "ListRuntimeSigners" => forward!(
            body,
            gateway.runtime_preparation(),
            list_runtime_signers,
            v1::ListRuntimeSignersRequest
        ),
        "GetRuntimeSignerReceipt" => forward!(
            body,
            gateway.runtime_preparation(),
            get_runtime_signer_receipt,
            v1::GetRuntimeSignerReceiptRequest
        ),
        _ => Err(ApiError::from(Status::unimplemented(
            "unknown gateway method",
        ))),
    }
}

async fn watch(
    State(gateway): State<Gateway>,
    headers: HeaderMap,
    Query(mut request): Query<v1::WatchConversationRequest>,
) -> Result<Response, ApiError> {
    let permit = gateway
        .watches
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::from(Status::resource_exhausted("gateway watch limit")))?;
    if let Some(value) = headers.get("last-event-id") {
        let value = value
            .to_str()
            .map_err(|_| ApiError::from(Status::invalid_argument("invalid cursor")))?;
        if value.len() > 4096 {
            return Err(ApiError::from(Status::invalid_argument("invalid cursor")));
        }
        request.after_cursor = Some(value.to_owned());
    }
    let mut client = gateway.conversations();
    let upstream =
        tokio::time::timeout(Duration::from_secs(10), client.watch_conversation(request)).await;
    let stream: EventStream = match upstream {
        Ok(Ok(response)) => Box::pin(async_stream::stream! {
            let _permit = permit;
            let mut upstream = response.into_inner();
            while let Some(frame) = upstream.next().await {
                match frame {
                    Ok(frame) => match frame_event(&frame) {
                        Ok(event) => yield Ok(event),
                        Err(error) => { yield Ok(fault(&error)); break; }
                    },
                    Err(error) => { yield Ok(fault(&error)); break; }
                }
            }
        }),
        result => {
            let error = match result {
                Ok(Err(error)) => error,
                _ => Status::deadline_exceeded("watch connection timed out"),
            };
            Box::pin(futures_util::stream::once(async move {
                let _permit = permit;
                Ok(fault(&error))
            }))
        }
    };
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}

fn frame_event(frame: &v1::WatchConversationResponse) -> Result<Event, Status> {
    let mut event = Event::default()
        .event("frame")
        .json_data(frame)
        .map_err(|_| Status::internal("frame encoding failed"))?;
    let cursor = match &frame.frame {
        Some(v1::watch_conversation_response::Frame::Snapshot(value)) => Some(&value.resume_cursor),
        Some(v1::watch_conversation_response::Frame::Update(value)) => Some(&value.cursor),
        _ => None,
    };
    if let Some(cursor) = cursor {
        event = event.id(cursor);
    }
    Ok(event)
}

fn fault(status: &Status) -> Event {
    Event::default()
        .event("fault")
        .data(error_body(status).to_string())
}

fn decode<T: DeserializeOwned>(body: Value) -> Result<T, ApiError> {
    serde_json::from_value(body)
        .map_err(|_| ApiError::from(Status::invalid_argument("invalid request JSON")))
}

fn encode(value: impl Serialize) -> Result<Value, ApiError> {
    serde_json::to_value(value)
        .map_err(|_| ApiError::from(Status::internal("response encoding failed")))
}

fn error_body(status: &Status) -> Value {
    use prost::Message as _;
    let reason = RichStatus::decode(status.details())
        .ok()
        .and_then(|rich| {
            rich.details.into_iter().find(|detail| {
                detail.type_url == "type.googleapis.com/ayni.orchestrator.v1.ErrorDetail"
            })
        })
        .and_then(|detail| v1::ErrorDetail::decode(detail.value.as_slice()).ok())
        .and_then(|detail| v1::ErrorReason::try_from(detail.reason).ok())
        .map(|reason| reason.as_str_name());
    // Keep diagnostics private. This fixed operator instruction is safe to show.
    let message = match (status.code(), status.message()) {
        (Code::FailedPrecondition, crate::publication_review::INDEPENDENT_CHECKS_REQUIRED) => {
            crate::publication_review::INDEPENDENT_CHECKS_REQUIRED
        }
        _ => "Workflow request could not complete",
    };
    json!({"code": format!("{:?}", status.code()), "reason": reason, "message": message, "requestId": status.metadata().get("x-request-id").and_then(|value| value.to_str().ok())})
}

#[derive(Clone, PartialEq, prost::Message)]
struct RichStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
    #[prost(message, repeated, tag = "3")]
    details: Vec<prost_types::Any>,
}

pub struct ApiError(Status);
impl From<Status> for ApiError {
    fn from(value: Status) -> Self {
        Self(value)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let code = match self.0.code() {
            Code::InvalidArgument => StatusCode::BAD_REQUEST,
            Code::PermissionDenied => StatusCode::FORBIDDEN,
            Code::NotFound | Code::Unimplemented => StatusCode::NOT_FOUND,
            Code::AlreadyExists | Code::Aborted | Code::FailedPrecondition => StatusCode::CONFLICT,
            Code::ResourceExhausted => StatusCode::TOO_MANY_REQUESTS,
            Code::Unavailable | Code::DeadlineExceeded => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (code, Json(error_body(&self.0))).into_response()
    }
}

#[cfg(test)]
mod tests;
