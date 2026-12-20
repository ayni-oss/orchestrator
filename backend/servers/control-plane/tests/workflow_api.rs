#[path = "support/plan_acceptance.rs"]
mod plan_acceptance;

#[path = "support/gateway.rs"]
mod gateway;

#[path = "support/discovery.rs"]
mod discovery;

#[path = "support/same_pr.rs"]
mod same_pr;

use ayni_orchestrator_api::v1::{
    CreateConversationRequest, CreateProjectRequest, CreateWorkspaceRequest,
    GetConversationSnapshotRequest, ListConversationHistoryRequest, SendMessageRequest,
    WatchConversationRequest,
    project_conversation_service_client::ProjectConversationServiceClient,
    project_service_client::ProjectServiceClient,
};
use ayni_orchestrator_control_plane::{WorkflowReadiness, router, serve_grpc};
use ayni_orchestrator_workflow_postgres::WorkflowStore;
use http_body_util::BodyExt as _;
use std::{env, error::Error, io, net::SocketAddr, time::Duration};
use tokio::sync::watch;
use tonic::{Code, Request, transport::Channel};
use tower::ServiceExt as _;
use uuid::Uuid;

const TEST_URL_VARIABLE: &str = "AYNI_POSTGRES_FEASIBILITY_URL";
const TEST_ROLE_VARIABLE: &str = "AYNI_POSTGRES_RUNTIME_FEASIBILITY_ROLE";
type TestResult<T = ()> = Result<T, Box<dyn Error>>;
type TestServer = (
    SocketAddr,
    watch::Sender<bool>,
    tokio::task::JoinHandle<Result<(), io::Error>>,
);

#[tokio::test]
#[ignore = "requires the disposable PostgreSQL gate"]
async fn trusted_listener_and_readiness_cover_private_workflow_boundary() -> TestResult {
    let database_url = env::var(TEST_URL_VARIABLE)
        .map_err(|_| io::Error::other(format!("{TEST_URL_VARIABLE} is required")))?;
    let runtime_role = env::var(TEST_ROLE_VARIABLE)
        .map_err(|_| io::Error::other(format!("{TEST_ROLE_VARIABLE} is required")))?;
    ayni_orchestrator_workflow_postgres::validate_for_runtime(&database_url, &runtime_role).await?;

    let readiness = router(WorkflowReadiness::new(database_url.clone(), runtime_role));
    let response = readiness
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/readyz")
                .body(axum::body::Body::empty())?,
        )
        .await?;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let _ = response.into_body().collect().await?;
    let metrics = readiness
        .oneshot(
            axum::http::Request::builder()
                .uri("/metrics")
                .body(axum::body::Body::empty())?,
        )
        .await?;
    assert_eq!(metrics.status(), axum::http::StatusCode::OK);
    let metrics = String::from_utf8(metrics.into_body().collect().await?.to_bytes().to_vec())?;
    assert!(metrics.contains("workflow_database_ready 1"));
    assert!(metrics.contains("workflow_"));
    assert!(!metrics.contains("durable admission"));
    assert!(!metrics.contains("postgresql://"));

    let (address, shutdown, server) = start_server(&database_url)?;
    let channel = connect(address).await?;
    exercise_hierarchy_and_admission(channel.clone()).await?;
    same_pr::exercise(address, channel, &WorkflowStore::new(database_url)).await?;
    gateway::exercise(address).await?;
    shutdown.send(true)?;
    server.await??;
    Ok(())
}

#[tokio::test]
#[ignore = "requires loopback networking; run cargo xtask test loopback"]
async fn readiness_fails_closed_and_listener_rejects_public_bind_requires_loopback() -> TestResult {
    let readiness = router(WorkflowReadiness::new(
        "postgresql://127.0.0.1:1/unavailable",
        "ayni_runtime",
    ));
    let response = readiness
        .oneshot(
            axum::http::Request::builder()
                .uri("/readyz")
                .body(axum::body::Body::empty())?,
        )
        .await?;
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );

    let (_sender, receiver) = watch::channel(false);
    let error = serve_grpc(
        "0.0.0.0:50051".parse()?,
        WorkflowStore::new("postgresql://127.0.0.1:1/unavailable"),
        receiver,
    )
    .await;
    assert!(error.is_err());
    prove_database_unavailable().await
}

async fn prove_database_unavailable() -> TestResult {
    let unavailable = "postgresql://127.0.0.1:1/unavailable";
    let (address, shutdown, server) = start_server(unavailable)?;
    let channel = connect(address).await?;
    let mut projects = ProjectServiceClient::new(channel.clone());
    let mut conversations = ProjectConversationServiceClient::new(channel);
    let nonce = Uuid::now_v7().to_string();
    let admission = projects
        .create_workspace(request(
            CreateWorkspaceRequest {
                idempotency_key: format!("unavailable-{nonce}"),
                display_name: "Unavailable database".to_owned(),
            },
            &nonce,
        ))
        .await
        .err()
        .ok_or("admission unexpectedly succeeded without PostgreSQL")?;
    assert_eq!(admission.code(), Code::Unavailable);
    let observation = conversations
        .get_conversation_snapshot(request(
            GetConversationSnapshotRequest {
                workspace_id: nonce.clone(),
                project_id: nonce.clone(),
                conversation_id: nonce.clone(),
            },
            &nonce,
        ))
        .await
        .err()
        .ok_or("observation unexpectedly succeeded without PostgreSQL")?;
    assert_eq!(observation.code(), Code::Unavailable);
    let invalid = conversations
        .start_reviewed_task(request(
            ayni_orchestrator_api::v1::StartReviewedTaskRequest::default(),
            &nonce,
        ))
        .await
        .err()
        .ok_or("a reviewed start requires a task and the original review")?;
    assert_eq!(invalid.code(), Code::InvalidArgument);
    assert_eq!(
        invalid
            .metadata()
            .get("x-request-id")
            .and_then(|id| id.to_str().ok()),
        Some(nonce.as_str())
    );
    assert!(!invalid.details().is_empty());
    shutdown.send(true)?;
    server.await??;
    Ok(())
}

fn start_server(database_url: &str) -> TestResult<TestServer> {
    let reservation = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = reservation.local_addr()?;
    drop(reservation);
    let (shutdown, receiver) = watch::channel(false);
    let store = WorkflowStore::new(database_url.to_owned());
    let server = tokio::spawn(serve_grpc(address, store, receiver));
    Ok((address, shutdown, server))
}

async fn connect(address: SocketAddr) -> TestResult<Channel> {
    let endpoint = tonic::transport::Endpoint::from_shared(format!("http://{address}"))?;
    for _ in 0..50 {
        if let Ok(channel) = endpoint.connect().await {
            return Ok(channel);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Err(io::Error::other("trusted workflow listener did not become ready").into())
}

async fn exercise_hierarchy_and_admission(channel: Channel) -> TestResult {
    let nonce = Uuid::now_v7().to_string();
    let mut projects = ProjectServiceClient::new(channel.clone());
    let mut conversations = ProjectConversationServiceClient::new(channel);
    let workspace_key = format!("grpc-workspace-{nonce}");
    let workspace_request = CreateWorkspaceRequest {
        idempotency_key: workspace_key.clone(),
        display_name: "gRPC workspace".to_owned(),
    };
    let created = projects
        .create_workspace(request(workspace_request.clone(), &nonce))
        .await?
        .into_inner();
    let workspace = created.workspace.ok_or("workspace missing")?;
    let receipt = created.receipt.ok_or("workspace receipt missing")?;
    let replay = projects
        .create_workspace(request(workspace_request, &nonce))
        .await?
        .into_inner()
        .receipt
        .ok_or("replay receipt missing")?;
    assert_eq!(receipt.command_id, replay.command_id);

    let conflict = projects
        .create_workspace(request(
            CreateWorkspaceRequest {
                idempotency_key: workspace_key,
                display_name: "different payload".to_owned(),
            },
            &nonce,
        ))
        .await
        .err()
        .ok_or("changed idempotent payload unexpectedly succeeded")?;
    assert_eq!(conflict.code(), Code::AlreadyExists);
    assert!(!conflict.details().is_empty());
    assert!(conflict.metadata().get("x-request-id").is_some());

    let project = projects
        .create_project(request(
            CreateProjectRequest {
                idempotency_key: format!("grpc-project-{nonce}"),
                display_name: "gRPC project".to_owned(),
                workspace_id: workspace.id.clone(),
                goal: "exercise the private workflow contract".to_owned(),
            },
            &nonce,
        ))
        .await?
        .into_inner()
        .project
        .ok_or("project missing")?;
    exercise_conversation(&mut conversations, &nonce, &workspace.id, &project.id).await
}

async fn exercise_conversation(
    conversations: &mut ProjectConversationServiceClient<Channel>,
    nonce: &str,
    workspace_id: &str,
    project_id: &str,
) -> TestResult {
    let conversation = conversations
        .create_conversation(request(
            CreateConversationRequest {
                idempotency_key: format!("grpc-conversation-{nonce}"),
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                title: "gRPC conversation".to_owned(),
            },
            nonce,
        ))
        .await?
        .into_inner()
        .conversation
        .ok_or("conversation missing")?;
    prove_trace_admission(
        conversations,
        nonce,
        workspace_id,
        project_id,
        &conversation.id,
    )
    .await?;

    let snapshot = conversations
        .get_conversation_snapshot(request(
            GetConversationSnapshotRequest {
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                conversation_id: conversation.id.clone(),
            },
            nonce,
        ))
        .await?
        .into_inner()
        .snapshot
        .ok_or("snapshot missing")?;
    assert_eq!(snapshot.recent_messages.len(), 1);
    assert_eq!(snapshot.nonterminal_turns.len(), 1);

    let history = conversations
        .list_conversation_history(request(
            ListConversationHistoryRequest {
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                conversation_id: conversation.id.clone(),
                snapshot_id: snapshot.history_snapshot_id,
                before_sequence: 0,
                limit: 10,
            },
            nonce,
        ))
        .await?
        .into_inner();
    assert_eq!(history.records.len(), 1);

    exercise_watch(
        conversations,
        nonce,
        workspace_id,
        project_id,
        &conversation.id,
        snapshot.conversation_revision,
    )
    .await
}

async fn exercise_watch(
    conversations: &mut ProjectConversationServiceClient<Channel>,
    nonce: &str,
    workspace_id: &str,
    project_id: &str,
    conversation_id: &str,
    expected_revision: u64,
) -> TestResult {
    let mut watch = conversations
        .watch_conversation(request(
            WatchConversationRequest {
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                conversation_id: conversation_id.to_owned(),
                after_cursor: None,
            },
            nonce,
        ))
        .await?
        .into_inner();
    let first = tokio::time::timeout(Duration::from_secs(3), watch.message())
        .await??
        .ok_or("watch missing snapshot")?;
    let Some(ayni_orchestrator_api::v1::watch_conversation_response::Frame::Snapshot(
        watch_snapshot,
    )) = first.frame
    else {
        return Err("watch did not start at an atomic snapshot".into());
    };
    assert_eq!(watch_snapshot.conversation_revision, expected_revision);
    let response = conversations
        .send_message(request(
            SendMessageRequest {
                idempotency_key: format!("grpc-watch-message-{nonce}"),
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                conversation_id: conversation_id.to_owned(),
                content: "observed admission".into(),
                ..Default::default()
            },
            nonce,
        ))
        .await?
        .into_inner()
        .receipt
        .ok_or("receipt missing")?;
    let update = tokio::time::timeout(Duration::from_secs(3), watch.message())
        .await??
        .ok_or("watch missing durable update")?;
    let Some(ayni_orchestrator_api::v1::watch_conversation_response::Frame::Update(update)) =
        update.frame
    else {
        return Err("watch did not deliver admitted update".into());
    };
    assert_eq!(update.cursor, response.resume_cursor);
    assert_eq!(update.conversation_revision, response.conversation_revision);
    assert_eq!(
        update.kind,
        ayni_orchestrator_api::v1::ConversationUpdateKind::MessageAdmitted as i32
    );
    drop(watch);
    let cross_scope = conversations
        .watch_conversation(request(
            WatchConversationRequest {
                workspace_id: workspace_id.to_owned(),
                project_id: project_id.to_owned(),
                conversation_id: conversation_id.to_owned(),
                after_cursor: Some("workflow-cursor-v1:other:1".into()),
            },
            nonce,
        ))
        .await
        .err()
        .ok_or("cross-scope watch succeeded")?;
    assert_eq!(cross_scope.code(), Code::InvalidArgument);
    Ok(())
}

fn request<T>(message: T, request_id: &str) -> Request<T> {
    let mut request = Request::new(message);
    if let Ok(value) = request_id.parse() {
        request.metadata_mut().insert("x-request-id", value);
    }
    request
}

#[tokio::test]
#[ignore = "requires the disposable PostgreSQL gate"]
async fn plan_acceptance_client_recovers_exact_evidence_after_listener_restart() -> TestResult {
    let database_url = env::var(TEST_URL_VARIABLE)?;
    let (address, shutdown, server) = start_server(&database_url)?;
    connect(address).await?;
    let retained = plan_acceptance::run(format!("http://{address}"), None)
        .await
        .map_err(|error| io::Error::other(error.to_string()))?;
    shutdown.send(true)?;
    server.await??;
    let (address, shutdown, server) = start_server(&database_url)?;
    connect(address).await?;
    let verified = plan_acceptance::run(format!("http://{address}"), Some(retained))
        .await
        .map_err(|error| io::Error::other(error.to_string()))?;
    let result: serde_json::Value = serde_json::from_slice(&verified)?;
    assert_eq!(result["plan_admission_recovery"], "passed");
    shutdown.send(true)?;
    server.await??;
    Ok(())
}

struct DeveloperCli {
    address: SocketAddr,
    session: std::path::PathBuf,
}

impl DeveloperCli {
    async fn call(&self, args: &[&str], exit: i32) -> TestResult<serde_json::Value> {
        // Every invocation starts a new process. The CLI must talk only to
        // the isolated listener and never inherit the test database URL.
        let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_orchestrator"))
            .env_clear()
            .args([
                "--json",
                "--endpoint",
                &format!("http://{}", self.address),
                "--state",
            ])
            .arg(&self.session)
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await?;
        let response: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(
            output.status.code(),
            Some(exit),
            "{args:?} returned {response}"
        );
        Ok(response)
    }

    async fn review(&self, conversation: &str, plan: &str, version: &str) -> TestResult<String> {
        let result = self
            .call(
                &[
                    "plan",
                    "review",
                    "--conversation",
                    conversation,
                    "--plan",
                    plan,
                ],
                0,
            )
            .await?;
        assert_eq!(result["action"], "plan approve");
        assert_eq!(result["approvalRequired"], true);
        assert_eq!(result["review"]["version"]["id"], version);
        Ok(result["approvalDigest"]
            .as_str()
            .ok_or("approval digest missing")?
            .into())
    }

    async fn approve(
        &self,
        conversation: &str,
        plan: &str,
        digest: &str,
        exit: i32,
    ) -> TestResult<serde_json::Value> {
        self.call(
            &[
                "plan",
                "approve",
                "--conversation",
                conversation,
                "--plan",
                plan,
                "--approve",
                digest,
            ],
            exit,
        )
        .await
    }
}

async fn cli_draft(
    address: SocketAddr,
    client: &mut ProjectConversationServiceClient<Channel>,
) -> TestResult<ayni_orchestrator_api::v1::RevisePlanRequest> {
    use ayni_orchestrator_api::v1::{CreatePlanRequest, RevisePlanRequest};
    use prost::Message as _;
    #[derive(serde::Deserialize)]
    struct Evidence {
        revise: Vec<u8>,
    }
    // The acceptance client has already approved its original plan. Reuse
    // the same validated two-task content for a new, independently reviewable plan.
    let bytes = plan_acceptance::run(format!("http://{address}"), None)
        .await
        .map_err(|error| io::Error::other(error.to_string()))?;
    let seed: Evidence = serde_json::from_slice(&bytes)?;
    let mut revision = RevisePlanRequest::decode(seed.revise.as_slice())?;
    let initial = client
        .create_plan(CreatePlanRequest {
            workspace_id: revision.workspace_id.clone(),
            project_id: revision.project_id.clone(),
            conversation_id: revision.conversation_id.clone(),
            idempotency_key: Uuid::now_v7().to_string(),
            follows_plan_id: revision.plan_id,
            content: revision.content.clone(),
        })
        .await?
        .into_inner()
        .version
        .ok_or("CLI plan missing")?;
    revision.plan_id = initial.plan_id;
    revision.expected_version_id = initial.id;
    revision.idempotency_key = Uuid::now_v7().to_string();
    revision
        .content
        .as_mut()
        .ok_or("CLI content missing")?
        .title = "Revised before CLI approval".into();
    Ok(revision)
}

#[tokio::test]
#[ignore = "requires the disposable PostgreSQL gate"]
async fn developer_cli_rechecks_plan_and_reconstructs_confirmed_tasks() -> TestResult {
    let (address, shutdown, server) = start_server(&env::var(TEST_URL_VARIABLE)?)?;
    let mut client = ProjectConversationServiceClient::new(connect(address).await?);
    let revision = cli_draft(address, &mut client).await?;
    let dir = tempfile::tempdir()?;
    let cli = DeveloperCli {
        address,
        session: dir.path().join("session.json"),
    };
    let selected = cli
        .call(&["project", "use", &revision.project_id], 0)
        .await?;
    assert_eq!(selected["selection"]["workspace"], revision.workspace_id);
    assert_eq!(selected["selection"]["project"], revision.project_id);
    let conversation = &revision.conversation_id;
    let plan = &revision.plan_id;
    let first = cli
        .review(conversation, plan, &revision.expected_version_id)
        .await?;
    let head = client
        .revise_plan(revision.clone())
        .await?
        .into_inner()
        .version
        .ok_or("CLI revision missing")?;
    let stale = cli.approve(conversation, plan, &first, 4).await?;
    assert_eq!(stale["error"]["reason"], "conflict");
    let unapproved = client
        .get_plan_approval(ayni_orchestrator_api::v1::GetPlanApprovalRequest {
            workspace_id: revision.workspace_id.clone(),
            project_id: revision.project_id.clone(),
            conversation_id: conversation.clone(),
            plan_id: plan.clone(),
        })
        .await?
        .into_inner();
    assert!(unapproved.approval.is_none() && unapproved.tasks.is_empty());
    let current = cli.review(conversation, plan, &head.id).await?;
    assert_ne!(first, current);
    let admitted = cli.approve(conversation, plan, &current, 0).await?;
    assert_eq!(admitted["approval"]["versionId"], head.id);
    assert_eq!(admitted["approval"]["contentDigest"], head.content_digest);
    let pending = cli.call(&["pending"], 0).await?;
    assert!(pending["pending"].is_null());
    assert_eq!(pending["plan"], *plan);
    let retained = cli.call(&["status"], 0).await?;
    let fresh = DeveloperCli {
        address,
        session: dir.path().join("fresh.json"),
    };
    let rebuilt = fresh
        .call(
            &[
                "status",
                "--workspace",
                &revision.workspace_id,
                "--project",
                &revision.project_id,
                "--conversation",
                conversation,
                "--plan",
                plan,
            ],
            0,
        )
        .await?;
    assert_eq!(retained["run"], rebuilt["run"]);
    assert_eq!(rebuilt["run"]["approvalId"], admitted["approval"]["id"]);
    let tasks = rebuilt["run"]["tasks"]
        .as_array()
        .ok_or("missing CLI tasks")?;
    assert_eq!(tasks.len(), 2);
    for (index, task) in tasks.iter().enumerate() {
        assert_eq!(task["taskId"], admitted["approval"]["taskIds"][index]);
        assert!(task.get("attemptId").is_none());
    }
    shutdown.send(true)?;
    server.await??;
    Ok(())
}

async fn edit_cli_checks(
    cli: &DeveloperCli,
    version: &ayni_orchestrator_api::v1::PlanVersion,
    path: &str,
) -> TestResult<serde_json::Value> {
    use serde_json::json;
    let exported = cli
        .call(
            &[
                "plan",
                "checks",
                "--conversation",
                &version.conversation_id,
                "--plan",
                &version.plan_id,
                "--output",
                path,
            ],
            0,
        )
        .await?;
    assert_eq!(exported["path"], path);
    let mut grant: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(grant["plan_id"], version.plan_id);
    assert_eq!(grant["version_id"], version.id);
    assert_eq!(grant["engineering"]["read"], json!(["src/main.rs"]));
    assert_eq!(grant["engineering"]["edit"], json!(["src/main.rs"]));
    grant["engineering"]["create"] = json!(["tests/rounding.rs"]);
    grant["engineering"]["commands"] = json!(["cargo-test"]);
    grant["engineering"]["checks"] = json!([{
        "id":"round-half","bin":"round","args":["2.5"],"expectedStdout":"3\n","expectSuccess":true
    }]);
    grant["criteria"] = json!(["Round 2.5 up to 3.", "Review test names for clarity."]);
    grant["judgment_ids"] = json!(["test-names"]);
    std::fs::write(path, serde_json::to_vec_pretty(&grant)?)?;
    Ok(grant)
}

#[tokio::test]
#[ignore = "requires the disposable PostgreSQL gate"]
async fn developer_cli_edits_checks_and_approves_only_the_revised_permissions() -> TestResult {
    let (address, shutdown, server) = start_server(&env::var(TEST_URL_VARIABLE)?)?;
    let mut client = ProjectConversationServiceClient::new(connect(address).await?);
    let mut revision = cli_draft(address, &mut client).await?;
    let tasks = &mut revision.content.as_mut().ok_or("missing content")?.tasks;
    tasks.truncate(1);
    let spec = tasks.first_mut().ok_or("missing task")?;
    spec.depends_on.clear();
    spec.source_paths = vec!["src/main.rs".into()];
    spec.objective = "Round half up and add a regression test.".into();
    let version = client
        .revise_plan(revision)
        .await?
        .into_inner()
        .version
        .ok_or("missing one-task draft")?;
    let dir = tempfile::tempdir()?;
    let cli = DeveloperCli {
        address,
        session: dir.path().join("session.json"),
    };
    cli.call(&["project", "use", &version.project_id], 0)
        .await?;
    let conversation = &version.conversation_id;
    let plan = &version.plan_id;
    let original = cli.review(conversation, plan, &version.id).await?;
    let path = dir.path().join("checks.json");
    let path = path.to_str().ok_or("checks file path")?;
    let edited = edit_cli_checks(&cli, &version, path).await?;
    let apply = [
        "plan",
        "checks",
        "--conversation",
        conversation,
        "--plan",
        plan,
        "--grant",
        path,
    ];
    let revised = cli.call(&apply, 0).await?;
    let head = &revised["draft"]["version"];
    assert_ne!(head["id"], version.id);
    assert_ne!(head["contentDigest"], version.content_digest);
    assert_eq!(cli.call(&apply, 4).await?["error"]["reason"], "conflict");
    assert_eq!(
        cli.approve(conversation, plan, &original, 4).await?["error"]["reason"],
        "conflict"
    );
    let fresh = cli.call(&["plan", "review"], 0).await?;
    assert_eq!(fresh["review"]["version"], *head);
    assert_eq!(
        fresh["review"]["validation"]["contentDigest"],
        head["contentDigest"]
    );
    let reviewed = &head["content"]["tasks"][0];
    assert_eq!(reviewed["engineering"], edited["engineering"]);
    assert_eq!(reviewed["judgmentIds"], edited["judgment_ids"]);
    assert_eq!(reviewed["acceptanceCriteria"], edited["criteria"]);
    assert_eq!(reviewed["allowance"], edited["allowance"]);
    let current = fresh["approvalDigest"]
        .as_str()
        .ok_or("missing approval digest")?;
    assert_ne!(current, original);
    let admitted = cli.approve(conversation, plan, current, 0).await?;
    assert_eq!(admitted["approval"]["versionId"], head["id"]);
    assert_eq!(admitted["approval"]["contentDigest"], head["contentDigest"]);
    assert_eq!(admitted["tasks"][0]["specification"], *reviewed);
    assert_eq!(admitted["tasks"][0]["contentDigest"], head["contentDigest"]);
    let retained = client
        .get_plan_approval(ayni_orchestrator_api::v1::GetPlanApprovalRequest {
            workspace_id: version.workspace_id,
            project_id: version.project_id,
            conversation_id: version.conversation_id,
            plan_id: version.plan_id,
        })
        .await?
        .into_inner();
    assert_eq!(serde_json::to_value(retained.tasks)?, admitted["tasks"]);
    shutdown.send(true)?;
    server.await??;
    Ok(())
}

async fn prove_trace_admission(
    conversations: &mut ProjectConversationServiceClient<Channel>,
    nonce: &str,
    workspace_id: &str,
    project_id: &str,
    conversation_id: &str,
) -> TestResult {
    const PARENT: &str = "00-7431fc7927bb4f208986f2a4f2418dba-3f49c016c2df402b-01";
    let command = SendMessageRequest {
        idempotency_key: format!("grpc-message-{nonce}"),
        workspace_id: workspace_id.to_owned(),
        project_id: project_id.to_owned(),
        conversation_id: conversation_id.to_owned(),
        content: "durable admission".to_owned(),
        ..Default::default()
    };
    let mut traced = request(command.clone(), nonce);
    traced.metadata_mut().insert("traceparent", PARENT.parse()?);
    let admitted = conversations
        .send_message(traced)
        .await?
        .into_inner()
        .receipt
        .ok_or("receipt missing")?;
    let replay = conversations
        .send_message(request(command, nonce))
        .await?
        .into_inner()
        .receipt
        .ok_or("replay missing")?;
    assert_eq!(admitted, replay);
    let page = conversations
        .list_execution_timeline(ayni_orchestrator_api::v1::ListExecutionTimelineRequest {
            workspace_id: workspace_id.to_owned(),
            project_id: project_id.to_owned(),
            conversation_id: conversation_id.to_owned(),
            limit: 100,
            ..Default::default()
        })
        .await?
        .into_inner();
    let entry = page
        .entries
        .iter()
        .find(|entry| {
            entry
                .activity
                .as_ref()
                .is_some_and(|activity| activity.turn_id == admitted.turn_id)
        })
        .ok_or("turn timeline missing")?;
    assert_eq!(entry.trace_id, &PARENT[3..35]);
    let url = env::var(TEST_URL_VARIABLE)?;
    let (client, driver) = ayni_orchestrator_workflow_postgres::connect(&url).await?;
    let command_bytes: Vec<u8> = client
        .query_one(
            "SELECT event_bytes FROM workflow_outbox WHERE turn_id=$1 ORDER BY created_at LIMIT 1",
            &[&admitted.turn_id],
        )
        .await?
        .get(0);
    driver.abort();
    let (_, metadata, _) = ayni_orchestrator_events::workflow::decode_command(&command_bytes)?;
    assert_eq!(&metadata.traceparent[3..35], entry.trace_id);
    Ok(())
}
