//! Shared source catalog. Immutable receipts never assert runtime readiness.
use super::{
    StoreError, WorkflowStore, connections, new_id, require_project, require_workspace,
    validate_id, validate_key,
};
use serde::{Deserialize, Serialize};
use tokio_postgres::{IsolationLevel, Row, Transaction};

/// Local prerequisites only. Reading this snapshot grants no execution authority.
#[derive(Debug)]
pub struct RepositoryReadiness {
    pub workspace_available: bool,
    pub project_associated: bool,
    pub source_ready: bool,
    pub preparation_id: Option<String>,
    pub repository_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Repository {
    pub id: String,
    pub connection_id: String,
    pub installation_id: u64,
    pub provider_repository_id: u64,
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
    pub connected_at_unix_ms: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub idempotency_key: String,
    pub connection_id: String,
    pub connection_revision: u64,
    pub installation_id: u64,
    pub provider_repository_id: u64,
    pub state: String,
    pub safe_reason: String,
    pub repository: Option<Repository>,
    pub accepted_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
}
#[derive(Clone, Serialize)]
pub struct Connect<'a> {
    pub key: &'a str,
    pub connection_id: &'a str,
    pub expected_revision: u64,
    pub installation_id: u64,
    pub provider_repository_id: u64,
}
// Credential-bearing data is intentionally neither Debug nor Serialize.
pub struct SourceCredential {
    pub app_id: String,
    pub private_key_pem: String,
}
#[derive(Clone, Debug)]
pub struct ObservedRepository {
    pub provider_repository_id: u64,
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
}
fn integer(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::InvalidInput("provider identity"))
}
fn positive(value: u64) -> Result<i64, StoreError> {
    if value == 0 {
        return Err(StoreError::InvalidInput("provider identity"));
    }
    integer(value)
}
fn unsigned(row: &Row, name: &str) -> Result<u64, StoreError> {
    u64::try_from(row.get::<_, i64>(name)).map_err(|_| StoreError::CorruptState)
}
pub(super) fn repository(row: &Row) -> Result<Repository, StoreError> {
    Ok(Repository {
        id: row.get("id"),
        connection_id: row.get("connection_id"),
        installation_id: unsigned(row, "installation_id")?,
        provider_repository_id: unsigned(row, "provider_repository_id")?,
        full_name: row.get("full_name"),
        default_branch: row.get("default_branch"),
        private: row.get("private"),
        connected_at_unix_ms: unsigned(row, "connected_at_unix_ms")?,
    })
}
fn operation(row: &Row) -> Result<Operation, StoreError> {
    let result: String = row.get("result");
    Ok(Operation {
        id: row.get("id"),
        idempotency_key: row.get("idempotency_key"),
        connection_id: row.get("connection_id"),
        connection_revision: unsigned(row, "connection_revision")?,
        installation_id: unsigned(row, "installation_id")?,
        provider_repository_id: unsigned(row, "provider_repository_id")?,
        state: row.get("state"),
        safe_reason: row.get("safe_reason"),
        repository: if result.is_empty() {
            None
        } else {
            Some(serde_json::from_str(&result).map_err(|_| StoreError::CorruptState)?)
        },
        accepted_at_unix_ms: unsigned(row, "accepted_at_unix_ms")?,
        updated_at_unix_ms: unsigned(row, "updated_at_unix_ms")?,
    })
}
fn page_bounds(after: &str, limit: u32) -> Result<i64, StoreError> {
    if !after.is_empty() {
        validate_id(after, "after_id")?;
    }
    if limit > 100 {
        return Err(StoreError::InvalidInput("limit"));
    }
    Ok(i64::from(if limit == 0 { 50 } else { limit }))
}
fn page<T>(mut values: Vec<T>, limit: i64, id: impl Fn(&T) -> &str) -> (Vec<T>, String) {
    let next = if values.len() > usize::try_from(limit).unwrap_or(0) {
        values.pop();
        values.last().map_or_else(String::new, |v| id(v).to_owned())
    } else {
        String::new()
    };
    (values, next)
}
fn validate_observation(observed: &Result<ObservedRepository, &str>) -> Result<(), StoreError> {
    if let Ok(value) = observed {
        if value.full_name.len() > 256
            || value.full_name.split('/').count() != 2
            || value.full_name.split('/').any(str::is_empty)
            || value.full_name.chars().any(char::is_control)
            || value.default_branch.is_empty()
            || value.default_branch.len() > 256
            || value.default_branch.chars().any(char::is_control)
        {
            return Err(StoreError::InvalidInput("repository observation"));
        }
    } else if !matches!(
        observed,
        Err("github_key_invalid"
            | "github_authentication_failed"
            | "github_access_denied"
            | "github_rate_limited"
            | "github_unavailable"
            | "github_response_invalid"
            | "github_repository_unavailable"
            | "github_source_changed")
    ) {
        return Err(StoreError::InvalidInput("repository reason"));
    }
    Ok(())
}
async fn retain_repository(
    tx: &Transaction<'_>,
    op: &Operation,
    value: ObservedRepository,
) -> Result<(&'static str, &'static str, String), StoreError> {
    if value.provider_repository_id != op.provider_repository_id {
        return Err(StoreError::InvalidInput("repository identity"));
    }
    let provider = positive(value.provider_repository_id)?;
    let installation = positive(op.installation_id)?;
    tx.execute("INSERT INTO workflow_repositories (id,connection_id,installation_id,provider_repository_id,full_name,default_branch,private) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(provider_repository_id) DO NOTHING",&[&new_id(),&op.connection_id,&installation,&provider,&value.full_name,&value.default_branch,&value.private]).await?;
    let repo = repository(
        &tx.query_one(
            "SELECT * FROM workflow_repositories WHERE provider_repository_id=$1",
            &[&provider],
        )
        .await?,
    )?;
    if repo.connection_id != op.connection_id || repo.installation_id != op.installation_id {
        return Ok(("failed", "repository_already_connected", String::new()));
    }
    Ok((
        "completed",
        "",
        serde_json::to_string(&repo).map_err(|_| StoreError::CorruptState)?,
    ))
}

enum ReadinessLookup<'a> {
    CatalogId(&'a str),
    WorkspaceUrl(&'a str),
}

pub(super) async fn plan_repository_readiness(
    tx: &Transaction<'_>,
    workspace: &str,
    project: &str,
    url: &str,
) -> Result<Option<RepositoryReadiness>, StoreError> {
    readiness(tx, workspace, project, ReadinessLookup::WorkspaceUrl(url)).await
}

async fn readiness(
    tx: &Transaction<'_>,
    workspace: &str,
    project: &str,
    lookup: ReadinessLookup<'_>,
) -> Result<Option<RepositoryReadiness>, StoreError> {
    let (id, url) = match lookup {
        ReadinessLookup::CatalogId(id) => (Some(id), None),
        ReadinessLookup::WorkspaceUrl(url) => (None, Some(url)),
    };
    // As in task_repository, a single project association resolves GitHub name
    // collisions. Require the exact reviewed spelling before checking runtime.
    let rows = tx
        .query(
            "SELECT r.id, r.full_name, w.repository_id IS NOT NULL AS available,
                    p.repository_id IS NOT NULL AS associated,
                    c.enabled AND c.capability='source_control' AND c.provider='github'
                    AND c.status='ready' AND c.active_credential_revision<>'' AS source_ready
             FROM workflow_repositories r
             JOIN workflow_connections c ON c.id=r.connection_id
             LEFT JOIN workflow_workspace_repositories w ON w.workspace_id=$1 AND w.repository_id=r.id
             LEFT JOIN workflow_project_repositories p ON p.workspace_id=w.workspace_id
                AND p.repository_id=w.repository_id AND p.project_id=$2
             WHERE r.id=$3 OR (w.repository_id IS NOT NULL
                AND lower('https://github.com/'||r.full_name||'.git')=lower($4))
             ORDER BY associated DESC LIMIT 2",
            &[&workspace, &project, &id, &url],
        )
        .await?;
    let row = match rows.as_slice() {
        [row] => row,
        [first, second]
            if first.get::<_, bool>("associated") && !second.get::<_, bool>("associated") =>
        {
            first
        }
        _ => return Ok(None),
    };
    let repository_url = format!("https://github.com/{}.git", row.get::<_, &str>("full_name"));
    if url.is_some_and(|expected| expected != repository_url) {
        return Ok(None);
    }
    let workspace_available = row.get("available");
    let source_ready = workspace_available && row.get("source_ready");
    let preparation_id = if source_ready {
        super::runtime_preparations::verified_selection(tx, row.get("id")).await?
    } else {
        None
    };
    Ok(Some(RepositoryReadiness {
        workspace_available,
        project_associated: row.get("associated"),
        source_ready,
        preparation_id,
        repository_url,
    }))
}

impl WorkflowStore {
    /// Observe the workspace, project, source and current verified runtime together.
    /// # Errors
    /// Rejects invalid identities, a missing project or catalog entry and database failures.
    pub async fn repository_readiness(
        &self,
        workspace: &str,
        project: &str,
        repository: &str,
    ) -> Result<RepositoryReadiness, StoreError> {
        validate_id(workspace, "workspace_id")?;
        validate_id(project, "project_id")?;
        validate_id(repository, "repository_id")?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        require_project(&tx, workspace, project).await?;
        let result = readiness(
            &tx,
            workspace,
            project,
            ReadinessLookup::CatalogId(repository),
        )
        .await?
        .ok_or(StoreError::NotFound)?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }

    /// Identify the project's currently associated repository before source access.
    /// # Errors
    /// Fails closed if membership or the reviewed GitHub URL differs.
    pub async fn publication_repository(
        &self,
        workspace: &str,
        project: &str,
        id: &str,
        url: &str,
    ) -> Result<(Repository, u64), StoreError> {
        validate_id(id, "repository_id")?;
        let (client, driver) = crate::connect(&self.database_url).await?;
        let row = client
            .query_opt(
                "SELECT r.*, c.revision AS source_revision FROM workflow_repositories r
             JOIN workflow_workspace_repositories a ON a.repository_id=r.id
             JOIN workflow_project_repositories p ON p.workspace_id=a.workspace_id AND p.repository_id=a.repository_id
             JOIN workflow_connections c ON c.id=r.connection_id
             WHERE r.id=$1 AND a.workspace_id=$2 AND p.project_id=$3 AND c.enabled AND c.capability='source_control'
             AND c.provider='github' AND c.status='ready'",
                &[&id, &workspace, &project],
            )
            .await?
            .ok_or(StoreError::NotFound)?;
        let repo = repository(&row)?;
        if format!("https://github.com/{}.git", repo.full_name) != url {
            return Err(StoreError::TaskExecutionConflict);
        }
        let revision = unsigned(&row, "source_revision")?;
        driver.abort();
        Ok((repo, revision))
    }
    /// Load only the exact enabled active source credential under its connection lock.
    /// # Errors
    /// Reject invalid IDs, disabled/unvalidated sources, stale revisions and database errors.
    pub async fn repository_source(
        &self,
        id: &str,
        expected: u64,
    ) -> Result<SourceCredential, StoreError> {
        validate_id(id, "connection_id")?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let c = connections::locked(&tx, id).await?;
        if !c.enabled
            || c.provider != "github"
            || c.capability != "source_control"
            || c.revision != expected
            || c.active_credential_revision.is_empty()
        {
            return Err(StoreError::ConfigurationRevisionConflict);
        }
        let row=tx.query_one("SELECT value FROM workflow_connection_credentials WHERE connection_id=$1 AND revision_id=$2",&[&id,&c.active_credential_revision]).await?;
        let result = SourceCredential {
            app_id: c.app_id,
            private_key_pem: row.get(0),
        };
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Freeze intent before GitHub access; exact retries recover one accepted operation.
    /// # Errors
    /// Reject invalid inputs, conflicting keys, unavailable sources and database errors.
    pub async fn begin_repository_connect(
        &self,
        input: Connect<'_>,
    ) -> Result<Operation, StoreError> {
        validate_key(input.key)?;
        validate_id(input.connection_id, "connection_id")?;
        let installation = positive(input.installation_id)?;
        let provider = positive(input.provider_repository_id)?;
        let expected = positive(input.expected_revision)?;
        let safe = serde_json::to_string(&input).map_err(|_| StoreError::CorruptState)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        connections::serialize_key(&tx, input.key).await?;
        if let Some(row) = tx
            .query_opt(
                "SELECT * FROM workflow_repository_operations WHERE idempotency_key=$1",
                &[&input.key],
            )
            .await?
        {
            if row.get::<_, String>("safe_request") != safe {
                return Err(StoreError::IdempotencyConflict);
            }
            let result = operation(&row)?;
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        let c = connections::locked(&tx, input.connection_id).await?;
        if !c.enabled
            || c.provider != "github"
            || c.capability != "source_control"
            || c.revision != input.expected_revision
            || c.active_credential_revision.is_empty()
        {
            return Err(StoreError::ConfigurationRevisionConflict);
        }
        let row=tx.query_one("INSERT INTO workflow_repository_operations (id,idempotency_key,safe_request,connection_id,connection_revision,credential_revision,installation_id,provider_repository_id,state) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'accepted') RETURNING *",&[&new_id(),&input.key,&safe,&input.connection_id,&expected,&c.active_credential_revision,&installation,&provider]).await?;
        let result = operation(&row)?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Accept only reports for the frozen source generation; source rotations fence late results.
    /// # Errors
    /// Reject malformed observations, unknown operations and database/retained-state errors.
    pub async fn finish_repository_connect(
        &self,
        key: &str,
        observed: Result<ObservedRepository, &str>,
    ) -> Result<Operation, StoreError> {
        validate_key(key)?;
        validate_observation(&observed)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let original = tx
            .query_opt(
                "SELECT connection_id FROM workflow_repository_operations WHERE idempotency_key=$1",
                &[&key],
            )
            .await?
            .ok_or(StoreError::NotFound)?;
        let c = connections::locked(&tx, original.get("connection_id")).await?;
        let row = tx
            .query_one(
                "SELECT * FROM workflow_repository_operations WHERE idempotency_key=$1 FOR UPDATE",
                &[&key],
            )
            .await?;
        let op = operation(&row)?;
        if op.state != "accepted" {
            tx.commit().await?;
            driver.abort();
            return Ok(op);
        }
        let mut result = String::new();
        let (state, reason) = if !c.enabled
            || c.revision != op.connection_revision
            || c.active_credential_revision != row.get::<_, String>("credential_revision")
        {
            ("superseded", "github_source_changed")
        } else {
            match observed {
                Err(reason) => (
                    if matches!(reason, "github_unavailable" | "github_rate_limited") {
                        "accepted"
                    } else {
                        "failed"
                    },
                    reason,
                ),
                Ok(value) => {
                    let accepted = retain_repository(&tx, &op, value).await?;
                    result = accepted.2;
                    (accepted.0, accepted.1)
                }
            }
        };
        let row=tx.query_one("UPDATE workflow_repository_operations SET state=$2,safe_reason=$3,result=$4,updated_at_unix_ms=(extract(epoch FROM clock_timestamp())*1000)::bigint WHERE idempotency_key=$1 RETURNING *",&[&key,&state,&reason,&result]).await?;
        let result = operation(&row)?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Read a retained safe receipt without resuming work.
    /// # Errors
    /// Reject malformed/unknown keys or database errors.
    pub async fn get_repository_operation(&self, key: &str) -> Result<Operation, StoreError> {
        validate_key(key)?;
        let (client, driver) = crate::connect(&self.database_url).await?;
        let row = client
            .query_opt(
                "SELECT * FROM workflow_repository_operations WHERE idempotency_key=$1",
                &[&key],
            )
            .await?
            .ok_or(StoreError::NotFound)?;
        let result = operation(&row)?;
        driver.abort();
        Ok(result)
    }
    /// List retained source operations in bounded ID order.
    /// # Errors
    /// Reject invalid bounds and database/retained-state errors.
    pub async fn list_repository_operations(
        &self,
        after: &str,
        limit: u32,
    ) -> Result<(Vec<Operation>, String), StoreError> {
        let limit = page_bounds(after, limit)?;
        let (client, driver) = crate::connect(&self.database_url).await?;
        let rows = client
            .query(
                "SELECT * FROM workflow_repository_operations WHERE ($1='' OR id<$1) ORDER BY id DESC LIMIT $2",
                &[&after, &(limit + 1)],
            )
            .await?;
        let values = rows.iter().map(operation).collect::<Result<Vec<_>, _>>()?;
        driver.abort();
        Ok(page(values, limit, |v| &v.id))
    }
    /// List shared catalog entries or associations after checking the complete project scope.
    /// # Errors
    /// Reject invalid scope/bounds, missing project and database errors.
    pub async fn list_repositories(
        &self,
        scope: Option<(&str, &str)>,
        after: &str,
        limit: u32,
    ) -> Result<(Vec<Repository>, String), StoreError> {
        let limit = page_bounds(after, limit)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let rows = if let Some((workspace, project)) = scope {
            validate_id(workspace, "workspace_id")?;
            validate_id(project, "project_id")?;
            require_project(&tx, workspace, project).await?;
            tx.query("SELECT r.* FROM workflow_repositories r JOIN workflow_workspace_repositories a ON a.repository_id=r.id WHERE a.workspace_id=$1 AND r.id>$2 ORDER BY r.id LIMIT $3",&[&workspace,&after,&(limit+1)]).await?
        } else {
            tx.query(
                "SELECT * FROM workflow_repositories WHERE id>$1 ORDER BY id LIMIT $2",
                &[&after, &(limit + 1)],
            )
            .await?
        };
        let values = rows.iter().map(repository).collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        driver.abort();
        Ok(page(values, limit, |v| &v.id))
    }
    /// List the catalog repositories made available to a workspace.
    ///
    /// # Errors
    /// Reject invalid bounds, missing workspace and database errors.
    pub async fn list_workspace_repositories(
        &self,
        workspace: &str,
        after: &str,
        limit: u32,
    ) -> Result<(Vec<Repository>, String), StoreError> {
        validate_id(workspace, "workspace_id")?;
        let limit = page_bounds(after, limit)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        require_workspace(&tx, workspace).await?;
        let rows = tx.query(
            "SELECT r.* FROM workflow_workspace_repositories a JOIN workflow_repositories r ON r.id=a.repository_id
             WHERE a.workspace_id=$1 AND a.repository_id>$2 ORDER BY a.repository_id LIMIT $3",
            &[&workspace, &after, &(limit + 1)],
        ).await?;
        let items = rows.iter().map(repository).collect::<Result<Vec<_>, _>>()?;
        tx.commit().await?;
        driver.abort();
        Ok(page(items, limit, |item| &item.id))
    }

    /// Set repository availability for every project in the workspace.
    ///
    /// # Errors
    /// Reject missing resources and conflicting retries.
    pub async fn set_workspace_repository(
        &self,
        key: &str,
        workspace: &str,
        repo: &str,
        available: bool,
    ) -> Result<String, StoreError> {
        validate_key(key)?;
        validate_id(workspace, "workspace_id")?;
        validate_id(repo, "repository_id")?;
        let safe = serde_json::to_string(&("workspace_repository", workspace, repo, available))
            .map_err(|_| StoreError::CorruptState)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        connections::serialize_key(&tx, key).await?;
        require_workspace(&tx, workspace).await?;
        if let Some(row) = tx.query_opt(
            "SELECT command_id,safe_request FROM workflow_repository_association_receipts WHERE idempotency_key=$1",
            &[&key],
        ).await? {
            if row.get::<_, String>("safe_request") != safe {
                return Err(StoreError::IdempotencyConflict);
            }
            let command = row.get(0);
            tx.commit().await?;
            driver.abort();
            return Ok(command);
        }
        lock_workspace_repository(&tx, workspace, repo).await?;
        if tx
            .query_opt("SELECT id FROM workflow_repositories WHERE id=$1", &[&repo])
            .await?
            .is_none()
        {
            return Err(StoreError::NotFound);
        }
        if available {
            tx.execute(
                "INSERT INTO workflow_workspace_repositories (workspace_id,repository_id) VALUES ($1,$2) ON CONFLICT DO NOTHING",
                &[&workspace, &repo],
            ).await?;
        } else {
            tx.execute(
                "DELETE FROM workflow_workspace_repositories WHERE workspace_id=$1 AND repository_id=$2",
                &[&workspace, &repo],
            ).await?;
        }
        let command = new_id();
        tx.execute(
            "INSERT INTO workflow_repository_association_receipts (idempotency_key,command_id,safe_request,repository_id) VALUES ($1,$2,$3,$4)",
            &[&key, &command, &safe, &repo],
        ).await?;
        tx.commit().await?;
        driver.abort();
        Ok(command)
    }

    /// Associate a repository available to the project’s workspace with one project.
    /// # Errors
    /// Reject invalid scope, missing resources, conflicting retries and unavailable source connections.
    pub async fn associate_repository(
        &self,
        key: &str,
        workspace: &str,
        project: &str,
        repo: &str,
    ) -> Result<(Repository, String), StoreError> {
        validate_key(key)?;
        for (value, field) in [
            (workspace, "workspace_id"),
            (project, "project_id"),
            (repo, "repository_id"),
        ] {
            validate_id(value, field)?;
        }
        let safe = serde_json::to_string(&(workspace, project, repo))
            .map_err(|_| StoreError::CorruptState)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        connections::serialize_key(&tx, key).await?;
        require_project(&tx, workspace, project).await?;
        let resource = repository(
            &tx.query_opt("SELECT * FROM workflow_repositories WHERE id=$1", &[&repo])
                .await?
                .ok_or(StoreError::NotFound)?,
        )?;
        if let Some(row)=tx.query_opt("SELECT command_id,safe_request FROM workflow_repository_association_receipts WHERE idempotency_key=$1",&[&key]).await? {
            if row.get::<_,String>("safe_request")!=safe {return Err(StoreError::IdempotencyConflict);}
            let command=row.get(0);tx.commit().await?;driver.abort();return Ok((resource,command));
        }
        lock_workspace_repository(&tx, workspace, repo).await?;
        if tx.query_opt(
            "SELECT 1 FROM workflow_workspace_repositories WHERE workspace_id=$1 AND repository_id=$2",
            &[&workspace, &repo],
        ).await?.is_none() {
            return Err(StoreError::NotFound);
        }
        let c = connections::locked(&tx, &resource.connection_id).await?;
        if !c.enabled || c.active_credential_revision.is_empty() {
            return Err(StoreError::ConfigurationRevisionConflict);
        }
        tx.execute("INSERT INTO workflow_project_repositories (workspace_id,project_id,repository_id) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",&[&workspace,&project,&repo]).await?;
        let command = new_id();
        tx.execute("INSERT INTO workflow_repository_association_receipts (idempotency_key,command_id,safe_request,repository_id) VALUES ($1,$2,$3,$4)",&[&key,&command,&safe,&repo]).await?;
        tx.commit().await?;
        driver.abort();
        Ok((resource, command))
    }
}

pub(super) async fn lock_workspace_repository(
    tx: &Transaction<'_>,
    workspace: &str,
    repo: &str,
) -> Result<(), StoreError> {
    // Serialize removal with attachment. The foreign key also protects direct SQL writes.
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtextextended($1 || ':' || $2, 40))",
        &[&workspace, &repo],
    )
    .await?;
    Ok(())
}

/// A trusted helper can supply a repository outside the catalog. A catalog
/// repository always requires its current project grant, even for that path.
/// Admission rechecks the grant after serializing with workspace removal.
pub(super) async fn task_repository(
    tx: &Transaction<'_>,
    workspace: &str,
    project: &str,
    url: &str,
    admit: bool,
) -> Result<Option<String>, StoreError> {
    let Some(canonical) = ayni_orchestrator_events::task_publication::github_repository(url) else {
        return Ok(None);
    };
    let candidates = tx
        .query(
            "SELECT r.id, p.repository_id IS NOT NULL AS associated
             FROM workflow_repositories r
             LEFT JOIN workflow_project_repositories p ON p.repository_id=r.id
                AND p.workspace_id=$1 AND p.project_id=$2
             WHERE lower('https://github.com/'||r.full_name||'.git')=lower($3)
             ORDER BY associated DESC LIMIT 2",
            &[&workspace, &project, &canonical],
        )
        .await?;
    let Some(first) = candidates.first() else {
        return Ok(None);
    };
    if !first.get::<_, bool>("associated")
        || candidates.get(1).is_some_and(|row| row.get("associated"))
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let id: String = first.get("id");
    if admit {
        lock_workspace_repository(tx, workspace, &id).await?;
    }
    let current = tx
        .query_opt(
            "SELECT 1 FROM workflow_project_repositories p
             JOIN workflow_repositories r ON r.id=p.repository_id
             JOIN workflow_connections c ON c.id=r.connection_id
             WHERE p.workspace_id=$1 AND p.project_id=$2 AND p.repository_id=$3
             AND ('https://github.com/'||r.full_name||'.git')=$4
             AND c.enabled AND c.capability='source_control' AND c.provider='github'
             AND c.status='ready' AND c.active_credential_revision<>''",
            &[&workspace, &project, &id, &canonical],
        )
        .await?;
    current.ok_or(StoreError::TaskExecutionConflict)?;
    Ok(Some(id))
}
