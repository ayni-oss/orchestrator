//! Service registration for the trusted workflow listener.
use super::{MAX_RESPONSE_BYTES, WorkflowGrpc, WorkflowStore, runtime_preparation, v1};
use crate::telemetry::Telemetry;
use axum::{http::Request, response::IntoResponse};
use ayni_orchestrator_api::FILE_DESCRIPTOR_SET;
use prost::Message as _;
use prost_types::FileDescriptorSet;
use std::{collections::BTreeSet, convert::Infallible, io, net::SocketAddr};
use tokio::sync::watch;
use tonic::{
    body::Body, codegen::Service, server::NamedService, service::RoutesBuilder, transport::Server,
};
use tonic_health::ServingStatus;
use v1::{
    connection_service_server::ConnectionServiceServer,
    debug_logs_service_server::DebugLogsServiceServer,
    project_conversation_service_server::ProjectConversationServiceServer,
    project_service_server::ProjectServiceServer,
    repository_service_server::RepositoryServiceServer,
    runtime_preparation_service_server::RuntimePreparationServiceServer,
};

const MAX_REQUEST_BYTES: usize = 9 * 1024 * 1024;
const SMALL_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct WorkflowRoutes {
    builder: RoutesBuilder,
    names: BTreeSet<&'static str>,
}

impl WorkflowRoutes {
    fn add<S>(&mut self, service: S)
    where
        S: Service<Request<Body>, Error = Infallible>
            + NamedService
            + Clone
            + Send
            + Sync
            + 'static,
        S::Response: IntoResponse,
        S::Future: Send + 'static,
    {
        self.names.insert(S::NAME);
        self.builder.add_service(service);
    }

    fn descriptors(&self) -> Result<FileDescriptorSet, prost::DecodeError> {
        let mut descriptors = FileDescriptorSet::decode(FILE_DESCRIPTOR_SET)?;
        for file in &mut descriptors.file {
            // Some files define services mounted on different listeners. Filtering the
            // definitions also scopes FileContainingSymbol and FileByFilename.
            let package = file.package.as_deref().unwrap_or_default();
            let count = file.service.len();
            file.service.retain(|service| {
                self.names
                    .contains(format!("{package}.{}", service.name()).as_str())
            });
            if file.service.len() != count {
                // Source locations refer to indices in the original service list.
                file.source_code_info = None;
            }
        }
        Ok(descriptors)
    }
}

/// Serve the trusted-loopback workflow API.
///
/// # Errors
/// Returns an I/O error when the listener or reflection service fails.
pub async fn serve(
    address: SocketAddr,
    store: WorkflowStore,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    if !address.ip().is_loopback() {
        return Err(io::Error::other(
            "trusted workflow gRPC listener must use loopback",
        ));
    }
    let telemetry = Telemetry::new(store.clone()).with_shutdown(shutdown.clone());
    let api = WorkflowGrpc::new(store);
    let mut routes = WorkflowRoutes::default();
    routes.add(DebugLogsServiceServer::new(telemetry));
    routes.add(
        RuntimePreparationServiceServer::new(api.clone())
            .max_decoding_message_size(SMALL_REQUEST_BYTES)
            .max_encoding_message_size(MAX_RESPONSE_BYTES),
    );
    routes.add(
        RepositoryServiceServer::new(api.clone())
            .max_decoding_message_size(MAX_REQUEST_BYTES)
            .max_encoding_message_size(MAX_RESPONSE_BYTES),
    );
    routes.add(
        ConnectionServiceServer::new(api.clone())
            .max_decoding_message_size(SMALL_REQUEST_BYTES)
            .max_encoding_message_size(MAX_RESPONSE_BYTES),
    );
    routes.add(
        ProjectServiceServer::new(api.clone())
            .max_decoding_message_size(MAX_REQUEST_BYTES)
            .max_encoding_message_size(MAX_RESPONSE_BYTES),
    );
    routes.add(
        ProjectConversationServiceServer::new(api.clone())
            .max_decoding_message_size(MAX_REQUEST_BYTES)
            .max_encoding_message_size(MAX_RESPONSE_BYTES),
    );

    let (reporter, health) = tonic_health::server::health_reporter();
    routes.add(health);
    let reflection = tonic_reflection::server::Builder::configure()
        .register_file_descriptor_set(routes.descriptors().map_err(io::Error::other)?)
        .register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET)
        .build_v1()
        .map_err(io::Error::other)?;
    routes.add(reflection);
    for name in routes.names {
        reporter
            .set_service_status(name, ServingStatus::Serving)
            .await;
    }

    let onboarding = tokio::spawn(runtime_preparation::onboarding::run(api, shutdown.clone()));
    let result = Server::builder()
        .add_routes(routes.builder.routes())
        .serve_with_shutdown(address, async move {
            if !*shutdown.borrow() {
                let _ = shutdown.changed().await;
            }
        })
        .await
        .map_err(io::Error::other);
    onboarding.abort();
    result
}
