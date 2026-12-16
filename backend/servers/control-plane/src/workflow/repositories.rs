//! Local-operator source discovery, durable catalog admission and project association.
pub(super) mod github;
mod inspection;
use super::{RequestContext, WorkflowGrpc, v1};
use ayni_orchestrator_workflow_postgres::{
    StoreError,
    store::repositories::{self, Connect, Operation},
};
use std::time::Duration;
use tonic::{Request, Response, Status};

/// Mint only a repository-scoped, read-only installation token for a source worker.
/// The App key remains inside the control plane and never enters worker reports.
pub async fn installation_read_token(
    source: &repositories::SourceCredential,
    installation: u64,
    repository: u64,
) -> Result<String, &'static str> {
    identity(installation).map_err(|_| "github_response_invalid")?;
    identity(repository).map_err(|_| "github_response_invalid")?;
    github::Github::new(source)?
        .installation_token(installation, Some(repository))
        .await
}

pub struct SigningPullAccess {
    pub token: Option<zeroize::Zeroizing<String>>,
    pub can_publish: bool,
}

pub async fn signing_pull_access(
    source: &repositories::SourceCredential,
    repository: &repositories::Repository,
    publish: bool,
) -> Result<SigningPullAccess, &'static str> {
    identity(repository.installation_id).map_err(|_| "github_response_invalid")?;
    identity(repository.provider_repository_id).map_err(|_| "github_response_invalid")?;
    github::Github::new(source)?
        .signing_pull_access(
            repository.installation_id,
            repository.provider_repository_id,
            publish,
        )
        .await
}

pub struct RuntimeSourceInputs {
    pub tree_sha: String,
    pub policy: Vec<u8>,
    pub lock: Vec<u8>,
    pub files: std::collections::BTreeMap<String, Vec<u8>>,
}

/// Retrieve bounded committed headers through the same immutable-object boundary
/// as static inspection. Complete checkout acquisition remains the source stage.
pub async fn runtime_source_inputs(
    source: &repositories::SourceCredential,
    repository: &repositories::Repository,
    commit: &str,
) -> Result<RuntimeSourceInputs, &'static str> {
    let client = github::Github::new(source)?;
    let frozen = client
        .frozen_source(
            repository.installation_id,
            repository.provider_repository_id,
            commit,
        )
        .await?;
    let policy = client
        .frozen_blob(&frozen, ".ayni.toml")
        .await?
        .ok_or("source_policy_missing")?;
    let lock = client
        .frozen_blob(&frozen, ".ayni.lock")
        .await?
        .ok_or("source_lock_missing")?;
    let parsed: ayni_core::EnvironmentLock =
        serde_json::from_slice(&lock).map_err(|_| "source_lock_invalid")?;
    let mut files = std::collections::BTreeMap::from([
        (".ayni.toml".into(), policy.clone()),
        (".ayni.lock".into(), lock.clone()),
    ]);
    let mut total = policy.len() + lock.len();
    for path in inspection::locked_paths(&parsed)? {
        if files.contains_key(&path) {
            continue;
        }
        let bytes = client
            .frozen_blob(&frozen, &path)
            .await?
            .ok_or("source_input_missing")?;
        total = total.saturating_add(bytes.len());
        if total > 8 * 1024 * 1024 {
            return Err("source_bounds_exceeded");
        }
        files.insert(path, bytes);
    }
    let mut result = inspection::empty_result();
    inspection::validate_inputs(&mut result, &files)?;
    if result.findings.iter().any(|finding| {
        matches!(
            finding.code.as_str(),
            "locked_input_digest_mismatch" | "lock_inputs_or_platform_invalid"
        )
    }) {
        return Err("source_inputs_invalid");
    }
    Ok(RuntimeSourceInputs {
        tree_sha: frozen.tree_sha,
        policy,
        lock,
        files,
    })
}
fn repository(value: repositories::Repository) -> v1::Repository {
    v1::Repository {
        id: value.id,
        connection_id: value.connection_id,
        installation_id: value.installation_id,
        provider_repository_id: value.provider_repository_id,
        full_name: value.full_name,
        default_branch: value.default_branch,
        private: value.private,
        connected_at_unix_ms: value.connected_at_unix_ms,
    }
}
fn readiness(
    snapshot: repositories::RepositoryReadiness,
    publisher_available: bool,
) -> v1::GetRepositoryReadinessResponse {
    use v1::RepositoryReadinessState as State;
    let research = if !snapshot.workspace_available {
        State::WorkspaceAccessRequired
    } else if !snapshot.source_ready {
        State::SourceUnavailable
    } else {
        State::Ready
    };
    let runtime = if research == State::Ready && snapshot.preparation_id.is_none() {
        State::VerifiedRuntimeRequired
    } else {
        research
    };
    let association = if research == State::Ready && !snapshot.project_associated {
        State::ProjectAssociationRequired
    } else {
        research
    };
    let execution = if association == State::Ready {
        runtime
    } else {
        association
    };
    let publication = if association == State::Ready && !publisher_available {
        State::PublisherUnavailable
    } else {
        association
    };
    v1::GetRepositoryReadinessResponse {
        workspace_available: snapshot.workspace_available,
        project_associated: snapshot.project_associated,
        research: research.into(),
        runtime: runtime.into(),
        execution: execution.into(),
        publication: publication.into(),
        preparation_id: snapshot.preparation_id.unwrap_or_default(),
    }
}
fn operation(value: Operation) -> v1::RepositoryOperation {
    v1::RepositoryOperation {
        id: value.id,
        idempotency_key: value.idempotency_key,
        connection_id: value.connection_id,
        connection_revision: value.connection_revision,
        installation_id: value.installation_id,
        provider_repository_id: value.provider_repository_id,
        state: value.state,
        safe_reason: value.safe_reason,
        repository: value.repository.map(repository),
        accepted_at_unix_ms: value.accepted_at_unix_ms,
        updated_at_unix_ms: value.updated_at_unix_ms,
    }
}
fn page(value: u32) -> Result<u32, Status> {
    if value > 1000 {
        return Err(Status::invalid_argument(
            "discovery page exceeds supported bounds",
        ));
    }
    Ok(value.max(1))
}
fn identity(value: u64) -> Result<(), Status> {
    if value == 0 || i64::try_from(value).is_err() {
        return Err(Status::invalid_argument("invalid provider identity"));
    }
    Ok(())
}
fn inspected(
    value: ayni_orchestrator_workflow_postgres::store::repository_inspections::Inspection,
) -> v1::RepositoryInspection {
    v1::RepositoryInspection {
        id: value.id,
        idempotency_key: value.idempotency_key,
        repository_id: value.repository_id,
        connection_revision: value.connection_revision,
        commit_sha: value.commit_sha,
        state: value.state,
        safe_reason: value.safe_reason,
        result: value.result.map(|r| v1::RepositoryInspectionResult {
            policy_digest: r.policy_digest,
            lock_digest: r.lock_digest,
            lock_fingerprint: r.lock_fingerprint,
            ayni_version: r.ayni_version,
            lock_schema: r.lock_schema,
            tools: r.tools,
            trust_key_ids: r.trust_key_ids,
            trusted_public_keys: r.trusted_public_keys.into_iter().collect(),
            findings: r
                .findings
                .into_iter()
                .map(|f| v1::RepositoryInspectionFinding {
                    code: f.code,
                    path: f.path,
                    action: f.action,
                })
                .collect(),
        }),
        accepted_at_unix_ms: value.accepted_at_unix_ms,
        updated_at_unix_ms: value.updated_at_unix_ms,
    }
}
#[tonic::async_trait]
impl v1::repository_service_server::RepositoryService for WorkflowGrpc {
    async fn get_repository_readiness(
        &self,
        request: Request<v1::GetRepositoryReadinessRequest>,
    ) -> Result<Response<v1::GetRepositoryReadinessResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let snapshot = self
            .store
            .repository_readiness(&value.workspace_id, &value.project_id, &value.repository_id)
            .await
            .map_err(|error| context.store(&error))?;
        let configured = crate::publication_authority::configured_for(
            &value.workspace_id,
            &snapshot.repository_url,
            &value.repository_id,
        );
        Ok(context.response(readiness(snapshot, configured)))
    }

    async fn list_repository_branches(
        &self,
        request: Request<v1::ListRepositoryBranchesRequest>,
    ) -> Result<Response<v1::ListRepositoryBranchesResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let page = page(value.page)?;
        let repo = self
            .store
            .inspection_repository(&value.repository_id)
            .await
            .map_err(|e| context.store(&e))?;
        let source = self
            .store
            .repository_source(&repo.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let result = match github::Github::new(&source) {
            Ok(client) => tokio::time::timeout(
                Duration::from_secs(9),
                client.branches(repo.installation_id, repo.provider_repository_id, page),
            )
            .await
            .unwrap_or(Err("github_unavailable")),
            Err(reason) => Err(reason),
        };
        self.store
            .repository_source(&repo.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(match result {
            Ok((branches, more)) => v1::ListRepositoryBranchesResponse {
                branches,
                next_page: if more && page < 1000 { page + 1 } else { 0 },
                safe_reason: String::new(),
            },
            Err(reason) => v1::ListRepositoryBranchesResponse {
                safe_reason: reason.into(),
                ..Default::default()
            },
        }))
    }
    async fn resolve_repository_default_commit(
        &self,
        request: Request<v1::ResolveRepositoryDefaultCommitRequest>,
    ) -> Result<Response<v1::ResolveRepositoryDefaultCommitResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let repo = self
            .store
            .inspection_repository(&value.repository_id)
            .await
            .map_err(|e| context.store(&e))?;
        let source = self
            .store
            .repository_source(&repo.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let result = match github::Github::new(&source) {
            Ok(client) => tokio::time::timeout(
                Duration::from_secs(20),
                client.default_commit(
                    repo.installation_id,
                    repo.provider_repository_id,
                    &value.branch,
                ),
            )
            .await
            .unwrap_or(Err("github_unavailable")),
            Err(reason) => Err(reason),
        };
        self.store
            .repository_source(&repo.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let response = match result {
            Ok((default_branch, commit_sha)) => v1::ResolveRepositoryDefaultCommitResponse {
                default_branch,
                commit_sha,
                safe_reason: String::new(),
            },
            Err(reason) => v1::ResolveRepositoryDefaultCommitResponse {
                safe_reason: reason.into(),
                ..Default::default()
            },
        };
        Ok(context.response(response))
    }
    async fn inspect_repository(
        &self,
        request: Request<v1::InspectRepositoryRequest>,
    ) -> Result<Response<v1::InspectRepositoryResponse>, Status> {
        use ayni_orchestrator_workflow_postgres::store::repository_inspections::Inspect;
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let mut op = self
            .store
            .begin_repository_inspection(Inspect {
                key: &value.idempotency_key,
                repository_id: &value.repository_id,
                expected_connection_revision: value.expected_connection_revision,
                commit_sha: &value.commit_sha,
            })
            .await
            .map_err(|e| context.store(&e))?;
        if op.state == "accepted" {
            let repo = self
                .store
                .inspection_repository(&op.repository_id)
                .await
                .map_err(|e| context.store(&e))?;
            let observed = match self
                .store
                .repository_source(&repo.connection_id, op.connection_revision)
                .await
            {
                Ok(source) => match github::Github::new(&source) {
                    Ok(client) => tokio::time::timeout(
                        Duration::from_secs(25),
                        inspection::inspect(&client, &repo, &op.commit_sha),
                    )
                    .await
                    .unwrap_or(Err("github_unavailable")),
                    Err(reason) => Err(reason),
                },
                Err(StoreError::ConfigurationRevisionConflict) => Err("github_source_changed"),
                Err(error) => return Err(context.store(&error)),
            };
            op = self
                .store
                .finish_repository_inspection(&op.idempotency_key, observed)
                .await
                .map_err(|e| context.store(&e))?;
        }
        tracing::info!(operation_id=%op.id,repository_id=%op.repository_id,commit=%op.commit_sha,state=%op.state,reason=%op.safe_reason,"Repository static inspection observed");
        Ok(context.response(v1::InspectRepositoryResponse {
            inspection: Some(inspected(op)),
        }))
    }
    async fn get_repository_inspection(
        &self,
        request: Request<v1::GetRepositoryInspectionRequest>,
    ) -> Result<Response<v1::GetRepositoryInspectionResponse>, Status> {
        let context = RequestContext::new(&request);
        let op = self
            .store
            .get_repository_inspection(&request.into_inner().idempotency_key)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::GetRepositoryInspectionResponse {
            inspection: Some(inspected(op)),
        }))
    }
    async fn list_repository_inspections(
        &self,
        request: Request<v1::ListRepositoryInspectionsRequest>,
    ) -> Result<Response<v1::ListRepositoryInspectionsResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (items, next) = self
            .store
            .list_repository_inspections(&value.repository_id, &value.after_id, value.limit)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::ListRepositoryInspectionsResponse {
            inspections: items.into_iter().map(inspected).collect(),
            next_after_id: next,
        }))
    }
    async fn list_github_installations(
        &self,
        request: Request<v1::ListGithubInstallationsRequest>,
    ) -> Result<Response<v1::ListGithubInstallationsResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let page = page(value.page)?;
        let source = self
            .store
            .repository_source(&value.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let result = match github::Github::new(&source) {
            Ok(client) => client.installations(page).await,
            Err(reason) => Err(reason),
        };
        // A rotated/disabled source cannot return a newly accepted observation.
        self.store
            .repository_source(&value.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let response = match result {
            Ok(items) => v1::ListGithubInstallationsResponse {
                next_page: if items.len() == 100 && page < 1000 {
                    page + 1
                } else {
                    0
                },
                installations: items
                    .into_iter()
                    .map(|v| v1::GithubInstallation {
                        installation_id: v.id,
                        account_login: v.login,
                        suspended: v.suspended,
                    })
                    .collect(),
                safe_reason: String::new(),
            },
            Err(reason) => v1::ListGithubInstallationsResponse {
                safe_reason: reason.into(),
                ..Default::default()
            },
        };
        Ok(context.response(response))
    }
    async fn list_github_repositories(
        &self,
        request: Request<v1::ListGithubRepositoriesRequest>,
    ) -> Result<Response<v1::ListGithubRepositoriesResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let page = page(value.page)?;
        identity(value.installation_id)?;
        let source = self
            .store
            .repository_source(&value.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let result = match github::Github::new(&source) {
            Ok(client) => tokio::time::timeout(
                Duration::from_secs(20),
                client.repositories(value.installation_id, page),
            )
            .await
            .unwrap_or(Err("github_unavailable")),
            Err(reason) => Err(reason),
        };
        self.store
            .repository_source(&value.connection_id, value.expected_connection_revision)
            .await
            .map_err(|e| context.store(&e))?;
        let response = match result {
            Ok(items) => v1::ListGithubRepositoriesResponse {
                next_page: if items.len() == 100 && page < 1000 {
                    page + 1
                } else {
                    0
                },
                repositories: items
                    .into_iter()
                    .map(|v| v1::GithubRepository {
                        provider_repository_id: v.provider_repository_id,
                        full_name: v.full_name,
                        default_branch: v.default_branch,
                        private: v.private,
                    })
                    .collect(),
                safe_reason: String::new(),
            },
            Err(reason) => v1::ListGithubRepositoriesResponse {
                safe_reason: reason.into(),
                ..Default::default()
            },
        };
        Ok(context.response(response))
    }
    async fn connect_repository(
        &self,
        request: Request<v1::ConnectRepositoryRequest>,
    ) -> Result<Response<v1::ConnectRepositoryResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let mut op = self
            .store
            .begin_repository_connect(Connect {
                key: &value.idempotency_key,
                connection_id: &value.connection_id,
                expected_revision: value.expected_connection_revision,
                installation_id: value.installation_id,
                provider_repository_id: value.provider_repository_id,
            })
            .await
            .map_err(|e| context.store(&e))?;
        if op.state == "accepted" {
            let observation = match self
                .store
                .repository_source(&op.connection_id, op.connection_revision)
                .await
            {
                Ok(source) => match github::Github::new(&source) {
                    Ok(client) => tokio::time::timeout(
                        Duration::from_secs(20),
                        client.repository(op.installation_id, op.provider_repository_id),
                    )
                    .await
                    .unwrap_or(Err("github_unavailable")),
                    Err(reason) => Err(reason),
                },
                Err(StoreError::ConfigurationRevisionConflict) => Err("github_source_changed"),
                Err(error) => return Err(context.store(&error)),
            };
            op = self
                .store
                .finish_repository_connect(&value.idempotency_key, observation)
                .await
                .map_err(|e| context.store(&e))?;
        }
        tracing::info!(operation_id=%op.id,connection_id=%op.connection_id,state=%op.state,reason=%op.safe_reason,"Repository source access observed");
        Ok(context.response(v1::ConnectRepositoryResponse {
            operation: Some(operation(op)),
        }))
    }
    async fn get_repository_operation(
        &self,
        request: Request<v1::GetRepositoryOperationRequest>,
    ) -> Result<Response<v1::GetRepositoryOperationResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let op = self
            .store
            .get_repository_operation(&value.idempotency_key)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::GetRepositoryOperationResponse {
            operation: Some(operation(op)),
        }))
    }
    async fn list_repository_operations(
        &self,
        request: Request<v1::ListRepositoryOperationsRequest>,
    ) -> Result<Response<v1::ListRepositoryOperationsResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (items, next) = self
            .store
            .list_repository_operations(&value.after_id, value.limit)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::ListRepositoryOperationsResponse {
            operations: items.into_iter().map(operation).collect(),
            next_after_id: next,
        }))
    }
    async fn list_repositories(
        &self,
        request: Request<v1::ListRepositoriesRequest>,
    ) -> Result<Response<v1::ListRepositoriesResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (items, next) = self
            .store
            .list_repositories(None, &value.after_id, value.limit)
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::ListRepositoriesResponse {
            repositories: items.into_iter().map(repository).collect(),
            next_after_id: next,
        }))
    }
    async fn list_workspace_repositories(
        &self,
        request: Request<v1::ListWorkspaceRepositoriesRequest>,
    ) -> Result<Response<v1::ListWorkspaceRepositoriesResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (items, next) = self
            .store
            .list_workspace_repositories(&value.workspace_id, &value.after_id, value.limit)
            .await
            .map_err(|error| context.store(&error))?;
        Ok(context.response(v1::ListWorkspaceRepositoriesResponse {
            repositories: items.into_iter().map(repository).collect(),
            next_after_id: next,
        }))
    }

    async fn set_workspace_repository(
        &self,
        request: Request<v1::SetWorkspaceRepositoryRequest>,
    ) -> Result<Response<v1::SetWorkspaceRepositoryResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let command_id = self
            .store
            .set_workspace_repository(
                &value.idempotency_key,
                &value.workspace_id,
                &value.repository_id,
                value.available,
            )
            .await
            .map_err(|error| context.store(&error))?;
        Ok(context.response(v1::SetWorkspaceRepositoryResponse { command_id }))
    }

    async fn associate_project_repository(
        &self,
        request: Request<v1::AssociateProjectRepositoryRequest>,
    ) -> Result<Response<v1::AssociateProjectRepositoryResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (item, command) = self
            .store
            .associate_repository(
                &value.idempotency_key,
                &value.workspace_id,
                &value.project_id,
                &value.repository_id,
            )
            .await
            .map_err(|e| context.store(&e))?;
        tracing::info!(workspace_id=%value.workspace_id,project_id=%value.project_id,repository_id=%item.id,command_id=%command,"Project repository associated");
        Ok(context.response(v1::AssociateProjectRepositoryResponse {
            repository: Some(repository(item)),
            command_id: command,
        }))
    }
    async fn list_project_repositories(
        &self,
        request: Request<v1::ListProjectRepositoriesRequest>,
    ) -> Result<Response<v1::ListProjectRepositoriesResponse>, Status> {
        let context = RequestContext::new(&request);
        let value = request.into_inner();
        let (items, next) = self
            .store
            .list_repositories(
                Some((&value.workspace_id, &value.project_id)),
                &value.after_id,
                value.limit,
            )
            .await
            .map_err(|e| context.store(&e))?;
        Ok(context.response(v1::ListProjectRepositoriesResponse {
            repositories: items.into_iter().map(repository).collect(),
            next_after_id: next,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        readiness, repositories::RepositoryReadiness, v1::RepositoryReadinessState as State,
    };

    fn available() -> RepositoryReadiness {
        RepositoryReadiness {
            workspace_available: true,
            project_associated: false,
            source_ready: true,
            preparation_id: None,
            repository_url: "https://github.com/fixture/project.git".into(),
        }
    }

    #[test]
    fn source_unavailability_blocks_all_capabilities() {
        for (workspace_available, reason) in [
            (false, State::WorkspaceAccessRequired),
            (true, State::SourceUnavailable),
        ] {
            let snapshot = RepositoryReadiness {
                workspace_available,
                source_ready: false,
                ..available()
            };
            let view = readiness(snapshot, true);
            assert_eq!(view.research(), reason);
            assert_eq!(view.execution(), reason);
            assert_eq!(view.runtime(), reason);
            assert_eq!(view.publication(), reason);
        }
    }

    #[test]
    fn discovery_execution_and_publisher_configuration_are_separate() {
        let view = readiness(available(), true);
        assert_eq!(view.research(), State::Ready);
        assert_eq!(view.execution(), State::ProjectAssociationRequired);
        assert_eq!(view.runtime(), State::VerifiedRuntimeRequired);
        assert_eq!(view.publication(), State::ProjectAssociationRequired);

        let mut pending = available();
        pending.project_associated = true;
        let view = readiness(pending, true);
        assert_eq!(view.execution(), State::VerifiedRuntimeRequired);
        assert_eq!(view.publication(), State::Ready);

        let mut verified = available();
        verified.project_associated = true;
        verified.preparation_id = Some("verified".into());
        let view = readiness(verified, false);
        assert_eq!(view.execution(), State::Ready);
        assert_eq!(view.runtime(), State::Ready);
        assert_eq!(view.preparation_id, "verified");
        assert_eq!(view.publication(), State::PublisherUnavailable);
    }
}
