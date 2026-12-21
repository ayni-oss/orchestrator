//! Canonical private-v1 workflow transport contract.
//!
//! Product semantics remain in the `PostgreSQL` authority and control-plane adapter.
//! This crate contains only generated transport types and request-bound validation.

/// The canonical `ayni.orchestrator.v1` private workflow package.
#[allow(clippy::all, clippy::pedantic, clippy::nursery)]
pub mod v1 {
    pub use ayni_orchestrator_telemetry::v1::*;
    tonic::include_proto!("ayni.orchestrator.v1");
    include!(concat!(env!("OUT_DIR"), "/ayni.orchestrator.v1.serde.rs"));
}

// Upload payloads never reveal private material through request diagnostics.
impl std::fmt::Debug for v1::ProvisionRuntimeSignerRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ProvisionRuntimeSignerRequest { private_upload: [REDACTED] }")
    }
}

pub use pbjson_types::Timestamp;

/// Transport-level validation shared by the trusted workflow adapter.
pub mod validation;

/// The canonical descriptor set used by trusted-loopback reflection and contract tests.
pub const FILE_DESCRIPTOR_SET: &[u8] =
    tonic::include_file_descriptor_set!("ayni_orchestrator_v1_descriptor");

#[cfg(test)]
mod tests {
    use prost::Message as _;
    use prost_types::FileDescriptorSet;
    use std::collections::{BTreeMap, BTreeSet};

    const REPOSITORY_METHODS: [&str; 16] = [
        "ListGithubInstallations",
        "ListGithubRepositories",
        "ConnectRepository",
        "GetRepositoryOperation",
        "ListRepositoryOperations",
        "ListRepositories",
        "ListWorkspaceRepositories",
        "SetWorkspaceRepository",
        "AssociateProjectRepository",
        "ListProjectRepositories",
        "GetRepositoryReadiness",
        "ListRepositoryBranches",
        "ResolveRepositoryDefaultCommit",
        "InspectRepository",
        "GetRepositoryInspection",
        "ListRepositoryInspections",
    ];

    const RUNTIME_PREPARATION_METHODS: [&str; 24] = [
        "StartRepositoryRuntime",
        "GetRuntimeProfile",
        "GetRepositoryRuntime",
        "ReviewRepositoryUpgrade",
        "OpenRepositoryUpgrade",
        "ReviewBuilderSigning",
        "OpenBuilderSigning",
        "GetRuntimeSigningPullRequest",
        "OpenRuntimeSigningPullRequest",
        "GetRepositoryRuntimeReceipt",
        "ProvisionRuntimeSigner",
        "RecoverRuntimeSignerProvisioning",
        "SaveRuntimeSigner",
        "StartRuntimePreparation",
        "GetRuntimePreparation",
        "ListRuntimePreparations",
        "GetRuntimePreparationReceipt",
        "CancelRuntimePreparation",
        "RetryRuntimePreparation",
        "SetRuntimeSignerEnabled",
        "GetRuntimeSigner",
        "DeleteRuntimeSigner",
        "ListRuntimeSigners",
        "GetRuntimeSignerReceipt",
    ];

    #[test]
    #[allow(
        clippy::too_many_lines,
        reason = "canonical service inventory is reviewed as one contract"
    )]
    fn descriptor_exposes_only_the_canonical_workflow_services() -> Result<(), prost::DecodeError> {
        let descriptor = FileDescriptorSet::decode(super::FILE_DESCRIPTOR_SET)?;
        let services = descriptor
            .file
            .iter()
            .flat_map(|file| &file.service)
            .filter_map(|service| {
                Some((
                    service.name.as_deref()?,
                    service
                        .method
                        .iter()
                        .filter_map(|method| method.name.as_deref())
                        .collect::<BTreeSet<_>>(),
                ))
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            services,
            BTreeMap::from([
                (
                    "ExecutionTelemetryService",
                    BTreeSet::from(["ExchangeTelemetry"])
                ),
                (
                    "DebugLogsService",
                    BTreeSet::from([
                        "GetDebugCapabilities",
                        "ListLogSources",
                        "ReadLogs",
                        "WatchLogs"
                    ])
                ),
                ("RepositoryService", BTreeSet::from(REPOSITORY_METHODS)),
                (
                    "RuntimePreparationService",
                    BTreeSet::from(RUNTIME_PREPARATION_METHODS),
                ),
                (
                    "ConnectionService",
                    BTreeSet::from([
                        "SaveGithubConnection",
                        "SaveProviderConnection",
                        "ValidateProviderConnection",
                        "SetConnectionEnabled",
                        "ValidateGithubConnection",
                        "GetConnection",
                        "CheckConnection",
                        "DeleteConnection",
                        "GetConnectionOperation",
                        "ListConnections",
                        "ListConnectionOperations",
                    ])
                ),
                (
                    "ProjectConversationService",
                    BTreeSet::from([
                        "AuthorizeOutcomeAssessments",
                        "GetOutcomeAssessmentStatus",
                        "ValidatePlanVersion",
                        "ApprovePlan",
                        "GetPlanApproval",
                        "GetPlanRun",
                        "GetProjectExecutionSnapshot",
                        "ListTasks",
                        "ConfirmTaskRecovery",
                        "RecordTaskRecovery",
                        "ListTaskRecovery",
                        "ListTaskFeedback",
                        "GetTask",
                        "PrepareTaskExecution",
                        "GetTaskExecution",
                        "ReviewTaskRun",
                        "StartReviewedTask",
                        "ReviewTaskPublication",
                        "StartTaskPublication",
                        "CancelTaskPublication",
                        "StartTaskExecution",
                        "CancelTaskExecution",
                        "GetCandidateEvidence",
                        "RecordCandidateDecision",
                        "ListTaskSteps",
                        "GetTaskAttempt",
                        "CreatePlan",
                        "RevisePlan",
                        "GetPlanVersion",
                        "ListPlans",
                        "ListPlanVersions",
                        "ListProviderCalls",
                        "CancelTurn",
                        "AcknowledgeProviderUncertainty",
                        "CreateConversation",
                        "GetConversationSnapshot",
                        "ListConversationHistory",
                        "ListExecutionTimeline",
                        "ListExecutionProgress",
                        "ListConversations",
                        "ListConversationSessions",
                        "ReplaceConversationSession",
                        "SendMessage",
                        "WatchConversation",
                    ]),
                ),
                (
                    "ProjectService",
                    BTreeSet::from([
                        "CreateProject",
                        "CreateWorkspace",
                        "RenameWorkspace",
                        "RenameProject",
                        "SetProjectGoal",
                        "ListWorkspaces",
                        "ListProjects",
                        "GetAgentConfiguration",
                        "UpdateAgentConfiguration",
                        "GetTurnInputs",
                        "GetTurnContextInputs"
                    ]),
                ),
            ])
        );
        Ok(())
    }
}
