use super::{TestResult, connect, start_server};
use ayni_orchestrator_api::{FILE_DESCRIPTOR_SET, v1};
use prost::Message as _;
use prost_types::{FileDescriptorProto, FileDescriptorSet};
use std::collections::BTreeSet;
use tonic::{Code, Status, transport::Channel};
use tonic_health::pb::{
    HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
};
use tonic_reflection::pb::v1::{
    ServerReflectionRequest, server_reflection_client::ServerReflectionClient,
    server_reflection_request::MessageRequest, server_reflection_response::MessageResponse,
};

const WORKER: &str = "ayni.orchestrator.v1.ExecutionTelemetryService";

async fn reflect(
    client: &mut ServerReflectionClient<Channel>,
    message: MessageRequest,
) -> Result<MessageResponse, Status> {
    let request = ServerReflectionRequest {
        host: String::new(),
        message_request: Some(message),
    };
    client
        .server_reflection_info(tokio_stream::iter([request]))
        .await?
        .into_inner()
        .message()
        .await?
        .and_then(|response| response.message_response)
        .ok_or_else(|| Status::internal("reflection reply missing"))
}

#[tokio::test]
#[ignore = "requires loopback networking; run cargo xtask test loopback"]
async fn discovery_matches_the_workflow_listener_requires_loopback() -> TestResult {
    let (address, shutdown, server) = start_server("postgresql://127.0.0.1:1/unavailable")?;
    let channel = connect(address).await?;
    let mut reflection = ServerReflectionClient::new(channel.clone());
    let MessageResponse::ListServicesResponse(list) =
        reflect(&mut reflection, MessageRequest::ListServices(String::new())).await?
    else {
        return Err("expected reflected service list".into());
    };
    let advertised: BTreeSet<_> = list
        .service
        .into_iter()
        .map(|service| service.name)
        .collect();
    let mut expected = BTreeSet::from([
        "grpc.health.v1.Health".to_owned(),
        "grpc.reflection.v1.ServerReflection".to_owned(),
    ]);
    for file in FileDescriptorSet::decode(FILE_DESCRIPTOR_SET)?.file {
        for service in &file.service {
            let name = format!("{}.{}", file.package(), service.name());
            if name != WORKER {
                expected.insert(name);
            }
        }
    }
    assert_eq!(advertised, expected);
    let mut health = HealthClient::new(channel.clone());
    for service in advertised {
        let response = health
            .check(HealthCheckRequest { service })
            .await?
            .into_inner();
        assert_eq!(response.status(), ServingStatus::Serving);
    }
    let missing = health
        .check(HealthCheckRequest {
            service: WORKER.into(),
        })
        .await
        .err()
        .ok_or("worker ingest advertised as healthy on the workflow listener")?;
    assert_eq!(missing.code(), Code::NotFound);

    let MessageResponse::FileDescriptorResponse(file) = reflect(
        &mut reflection,
        MessageRequest::FileByFilename("ayni/orchestrator/v1/telemetry.proto".into()),
    )
    .await?
    else {
        return Err("telemetry descriptor missing".into());
    };
    let bytes = file
        .file_descriptor_proto
        .first()
        .ok_or("empty telemetry descriptor")?;
    let file = FileDescriptorProto::decode(bytes.as_slice())?;
    let services: Vec<_> = file
        .service
        .iter()
        .map(prost_types::ServiceDescriptorProto::name)
        .collect();
    assert_eq!(services, ["DebugLogsService"]);
    for symbol in [WORKER.to_owned(), format!("{WORKER}.ExchangeTelemetry")] {
        let missing = reflect(
            &mut reflection,
            MessageRequest::FileContainingSymbol(symbol),
        )
        .await
        .err()
        .ok_or("worker service symbol returned by loopback reflection")?;
        assert_eq!(missing.code(), Code::NotFound);
    }
    v1::debug_logs_service_client::DebugLogsServiceClient::new(channel.clone())
        .get_debug_capabilities(v1::GetDebugCapabilitiesRequest {})
        .await?;
    let unmounted =
        v1::execution_telemetry_service_client::ExecutionTelemetryServiceClient::new(channel)
            .exchange_telemetry(tokio_stream::empty::<v1::ExchangeTelemetryRequest>())
            .await
            .err()
            .ok_or("worker RPC mounted on the workflow listener")?;
    assert_eq!(unmounted.code(), Code::Unimplemented);

    shutdown.send(true)?;
    server.await??;
    Ok(())
}
