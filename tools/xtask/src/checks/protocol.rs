use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde::Deserialize;
use std::{collections::BTreeMap, fs};

#[derive(Deserialize)]
struct DescriptorSet {
    file: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    name: String,
    package: String,
    #[serde(default)]
    service: Vec<Service>,
}

#[derive(Deserialize)]
struct Service {
    name: String,
    #[serde(default)]
    method: Vec<Method>,
}

#[derive(Deserialize)]
struct Method {
    name: String,
}

pub fn check() -> Result<()> {
    crate::command::run("buf", &["format", "--diff", "--exit-code", "proto"])?;
    crate::command::run("buf", &["lint", "proto"])?;
    ensure!(
        fs::read_to_string("proto/BASELINE")?.trim() == "workflow-m1-private-v1",
        "unexpected protocol baseline"
    );
    check_descriptor_set()?;
    let legacy = Regex::new(
        "GetWorkspace|UpdateWorkspace|ArchiveWorkspace|WatchProjects|ListProjectSummaries|GetProject(?:Request|Response|[^a-zA-Z0-9_]|$)|UpdateProject|ArchiveProject|UpdateProjectConversationSettings|CancelProjectAgentRun|GetProjectConversationContext|ListProjectConversationHistory|WatchProjectConversation|CreateProjectConversation|ListProjectConversations|GetProjectConversation|SendProjectMessage|DecideProjectPlan|DecideProjectProposal",
    )?;
    for path in crate::command::files()? {
        if !std::path::Path::new(&path).is_file() {
            continue;
        }
        if ["backend/", "clients/", "apps/", "dev/"]
            .iter()
            .any(|prefix| path.starts_with(prefix))
            && !path.contains("/src/generated/")
            && let Ok(source) = fs::read_to_string(&path)
        {
            ensure!(!legacy.is_match(&source), "superseded API consumer: {path}");
        }
    }
    listener_checks()
}

fn check_descriptor_set() -> Result<()> {
    let output = crate::command::output(
        "buf",
        &[
            "build",
            "proto",
            "--as-file-descriptor-set",
            "--exclude-imports",
            "--exclude-source-info",
            "--output",
            "-#format=json",
        ],
    )?;
    let descriptors: DescriptorSet = serde_json::from_str(&output)?;
    let version = Regex::new(r"^v[0-9]+$")?;
    let mut expected: BTreeMap<String, BTreeMap<String, Vec<String>>> =
        serde_json::from_str(include_str!("../../contracts/api-services.json"))?;
    for file in descriptors.file {
        let path = file.name;
        ensure!(
            file.package.starts_with("ayni."),
            "unexpected package in {path}"
        );
        ensure!(
            file.package
                .split('.')
                .filter(|part| version.is_match(part))
                .eq(["v1"]),
            "owned interface must remain v1: {path}"
        );
        ensure!(
            path.split('/')
                .filter(|part| version.is_match(part))
                .eq(["v1"]),
            "parallel interface version: {path}"
        );
        if file.service.is_empty() {
            continue;
        }
        let allowed = path
            .strip_prefix("ayni/orchestrator/v1/")
            .and_then(|name| expected.remove(name))
            .with_context(|| format!("unlisted gRPC service definition in {path}"))?;
        let actual: BTreeMap<_, _> = file
            .service
            .into_iter()
            .map(|service| {
                (
                    service.name,
                    service
                        .method
                        .into_iter()
                        .map(|method| method.name)
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        ensure!(
            actual == allowed,
            "unexpected canonical RPC surface in {path}"
        );
    }
    ensure!(
        expected.is_empty(),
        "missing canonical service definitions for {:?}",
        expected.keys()
    );
    Ok(())
}

fn listener_checks() -> Result<()> {
    let workflow = fs::read_to_string("proto/ayni/orchestrator/v1/workflow.proto")?;
    for name in [
        "CommandReceipt",
        "ConversationSnapshot",
        "ConversationHistoryRecord",
        "ConversationUpdate",
        "SchedulingState",
        "DispatchState",
        "ExecutionState",
        "PresentationState",
    ] {
        ensure!(
            Regex::new(&format!(r"\b(message|enum)\s+{name}\b"))?.is_match(&workflow),
            "missing canonical symbol: {name}"
        );
    }
    let configuration = fs::read_to_string("backend/servers/control-plane/src/configuration.rs")?;
    ensure!(
        configuration.contains("DEFAULT_GRPC_BIND_ADDRESS")
            && configuration.contains("\"127.0.0.1:50051\""),
        "trusted API default is not loopback"
    );
    let workflow = fs::read_to_string("backend/servers/control-plane/src/workflow/server.rs")?;
    ensure!(
        workflow.contains("if !address.ip().is_loopback()")
            && workflow.contains("DebugLogsServiceServer::new"),
        "workflow/debug-read authority must remain on loopback"
    );
    let telemetry = fs::read_to_string("backend/servers/control-plane/src/telemetry.rs")?;
    let listener = telemetry
        .split_once("pub async fn serve(")
        .context("missing telemetry listener")?
        .1
        .split("#[tonic::async_trait]")
        .next()
        .context("missing listener boundary")?;
    ensure!(
        listener.matches(".add_service(").count() == 1
            && listener.contains(".add_service(ExecutionTelemetryServiceServer::new")
            && listener.contains("telemetry authority unavailable"),
        "telemetry listener must be authenticated and ingestion-only"
    );
    println!("Canonical v1 contracts and loopback authority passed");
    Ok(())
}
