use super::{
    PublicationRun, SELECT, StoreError, Transaction, WorkflowStore, by_id, encode, lock, row,
    update,
};
use ayni_orchestrator_events::execution_diagnostics::{Diagnostic, Kind};
use ayni_orchestrator_events::task_publication::{
    PublicationOutcome, PublicationSupervisorRequest, PublicationWorkerRequest,
    PublicationWorkerResponse, oid,
};
impl WorkflowStore {
    /// Claim or recover publication work only within the configured repository binding.
    /// # Errors
    /// Rejects foreign scope and invalid workload identity.
    pub async fn publication_supervisor(
        &self,
        workspace: &str,
        repository: &str,
        request: &PublicationSupervisorRequest,
    ) -> Result<Option<PublicationRun>, StoreError> {
        let PublicationSupervisorRequest::Poll {
            workspace_id,
            repository: requested,
            pod_uid,
        } = request;
        if workspace_id != workspace || requested != repository {
            return Err(StoreError::TaskExecutionConflict);
        }
        validate_uid(pod_uid)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        let result = poll(&tx, workspace, repository, pod_uid).await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Apply one fenced publisher step; a consumed create permit can never be reset.
    /// # Errors
    /// Rejects expired ownership, conflicting commits/results and invalid state transitions.
    pub async fn publication_worker(
        &self,
        binding: (&str, &str),
        id: &str,
        generation: u64,
        uid: &str,
        request: &PublicationWorkerRequest,
    ) -> Result<PublicationWorkerResponse, StoreError> {
        let (workspace, repository) = binding;
        validate_uid(uid)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        let run = by_id(&tx, id).await?;
        require_owner(&run, (workspace, repository), generation, uid)?;
        let mut result = PublicationWorkerResponse::default();
        if let PublicationWorkerRequest::Report { outcome } = request
            && run.outcome.as_ref() == Some(outcome)
            && matches!(run.state.as_str(), "draft" | "blocked")
        {
            result.authorized = true;
            result.run = Some(run);
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        require_active(&tx, &run).await?;
        if expire(&tx, &run).await? {
            result.run = Some(by_id(&tx, id).await?);
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        require_membership(&tx, &run, request, self.catalog_publisher).await?;
        apply_request(&tx, &run, request, &mut result).await?;
        renew(&tx, id).await?;
        result.run = Some(by_id(&tx, id).await?);
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
}

async fn apply_request(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    request: &PublicationWorkerRequest,
    result: &mut PublicationWorkerResponse,
) -> Result<(), StoreError> {
    match request {
        PublicationWorkerRequest::Input => {
            result.command = Some(run.command.clone());
            result.source_pack = tx
                .query_one(
                    "SELECT source_pack FROM workflow_task_runs WHERE attempt_id=$1",
                    &[&run.command.attempt_id],
                )
                .await?
                .get(0);
            result.authorized = true;
        }
        PublicationWorkerRequest::BeginSigning { tree_sha } => {
            result.authorized = begin_signing(tx, run, tree_sha).await?;
        }
        PublicationWorkerRequest::Verified {
            tree_sha,
            commit_sha,
            bot_login,
            bot_user_id,
        } => {
            let app = run
                .command
                .app
                .as_ref()
                .ok_or(StoreError::TaskExecutionConflict)?;
            if app.bot_login != *bot_login
                || app.bot_user_id != *bot_user_id
                || run.tree_sha != *tree_sha
            {
                return Err(StoreError::TaskExecutionConflict);
            }
            prepared(tx, run, commit_sha, tree_sha).await?;
            result.authorized = true;
        }
        PublicationWorkerRequest::Prepared {
            commit_sha,
            tree_sha,
        } => {
            if run.command.app.is_some() {
                return Err(StoreError::TaskExecutionConflict);
            }
            prepared(tx, run, commit_sha, tree_sha).await?;
            result.authorized = true;
        }
        PublicationWorkerRequest::BeginCreate => {
            result.authorized = begin_create(tx, run).await?;
        }
        PublicationWorkerRequest::Report { outcome } => {
            report(tx, run, outcome).await?;
            retain_publication_diagnostic(tx, run, outcome).await?;
            result.authorized = true;
        }
    }
    Ok(())
}

// A claimed App run with a retained tree and no commit has consumed its signing permit.
// Lost responses cannot create a second object or authorize a branch write.
async fn begin_signing(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    tree: &str,
) -> Result<bool, StoreError> {
    if run.command.app.is_none() || run.state != "claimed" || !oid(tree) {
        return Err(StoreError::TaskExecutionConflict);
    }
    if !run.tree_sha.is_empty() {
        return Ok(false);
    }
    tx.execute(
        "UPDATE workflow_task_publications SET tree_sha=$2 WHERE publication_id=$1",
        &[&run.command.publication_id, &tree],
    )
    .await?;
    update(tx, &run.command, "publication_signing").await?;
    Ok(true)
}

// Only the transition from prepared consumes the single draft-creation permit.
// A repeated call after a lost response may observe the run but cannot send again.
async fn begin_create(tx: &Transaction<'_>, run: &PublicationRun) -> Result<bool, StoreError> {
    match run.state.as_str() {
        "creating" | "uncertain" => return Ok(false),
        "prepared" => {}
        _ => return Err(StoreError::TaskExecutionConflict),
    }
    let consumed = tx
        .execute(
            "UPDATE workflow_task_publications SET state='creating'
         WHERE publication_id=$1 AND state='prepared'",
            &[&run.command.publication_id],
        )
        .await?
        == 1;
    if consumed {
        update(tx, &run.command, "publication_creating").await?;
    }
    Ok(consumed)
}

async fn require_membership(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    request: &PublicationWorkerRequest,
    publisher: crate::store::CatalogPublisher,
) -> Result<(), StoreError> {
    // Recheck the approved route and membership at each grant.
    // A retained commit identity alone cannot renew a revoked grant.
    let check = match request {
        PublicationWorkerRequest::Input
        | PublicationWorkerRequest::Prepared { .. }
        | PublicationWorkerRequest::BeginSigning { .. }
        | PublicationWorkerRequest::Verified { .. } => true,
        PublicationWorkerRequest::BeginCreate => run.state == "prepared",
        PublicationWorkerRequest::Report { .. } => false,
    };
    if check {
        let command = &run.command;
        let catalog = crate::store::repositories::task_repository(
            tx,
            &command.workspace_id,
            &command.project_id,
            &command.repository,
            true,
        )
        .await?;
        if command.app.as_ref().is_some_and(|app| {
            catalog.as_ref() != Some(&app.catalog_repository_id)
                || publisher(
                    &command.workspace_id,
                    &command.repository,
                    &app.catalog_repository_id,
                )
                .as_ref()
                    != Some(app)
        }) {
            return Err(StoreError::TaskExecutionConflict);
        }
    }
    Ok(())
}

async fn retain_publication_diagnostic(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    outcome: &PublicationOutcome,
) -> Result<(), StoreError> {
    let mut diagnostic = Diagnostic::new(
        Kind::Task,
        &run.command.attempt_id,
        run.generation,
        "publication",
        "stage_report",
    );
    diagnostic
        .related_id
        .clone_from(&run.command.publication_id);
    diagnostic.pod_uid.clone_from(&run.pod_uid);
    diagnostic.outcome.clone_from(&outcome.state);
    diagnostic.reason = match outcome.safe_reason.as_str() {
        reason @ (""
        | "publication_create_uncertain"
        | "publication_expired"
        | "publication_identity_conflict"
        | "publication_no_changes"
        | "publication_ref_conflict"
        | "publication_signing_uncertain"
        | "publication_signature_invalid"
        | "publication_ref_uncertain"
        | "publication_source_invalid") => reason,
        _ => "publication_requires_attention",
    }
    .into();
    crate::store::execution_diagnostics::append(tx, &diagnostic).await
}
fn validate_uid(uid: &str) -> Result<(), StoreError> {
    let parsed = uuid::Uuid::parse_str(uid).map_err(|_| StoreError::InvalidInput("pod_uid"))?;
    if parsed.to_string() != uid {
        return Err(StoreError::InvalidInput("pod_uid"));
    }
    Ok(())
}
async fn renew(tx: &Transaction<'_>, id: &str) -> Result<(), StoreError> {
    tx.execute("UPDATE workflow_task_publications SET lease_until=clock_timestamp()+interval '90 seconds' WHERE publication_id=$1",&[&id]).await?;
    Ok(())
}
async fn require_active(tx: &Transaction<'_>, run: &PublicationRun) -> Result<(), StoreError> {
    if !matches!(
        run.state.as_str(),
        "claimed" | "prepared" | "creating" | "uncertain"
    ) {
        return Err(StoreError::TaskExecutionConflict);
    }
    let current:bool=tx.query_one("SELECT lease_until>clock_timestamp() FROM workflow_task_publications WHERE publication_id=$1",&[&run.command.publication_id]).await?.get(0);
    if !current {
        return Err(StoreError::TaskExecutionConflict);
    }
    Ok(())
}
async fn poll(
    tx: &Transaction<'_>,
    workspace: &str,
    repository: &str,
    uid: &str,
) -> Result<Option<PublicationRun>, StoreError> {
    // Only one writer may own this repository. When it yields, merge queued
    // writes and read-only rechecks by age. A renewed read goes behind the
    // existing queue, and once its lease ages out new arrivals cannot starve it.
    let active = tx
        .query_opt(
            &format!(
                "{SELECT} WHERE workspace_id=$1 AND repository=$2
                   AND state IN ('claimed','prepared','creating') FOR UPDATE"
            ),
            &[&workspace, &repository],
        )
        .await?;
    let selected = if let Some(writer) = active {
        writer
    } else {
        let next = tx
            .query_opt(
                &format!(
                    "{SELECT} WHERE workspace_id=$1 AND repository=$2
                    AND state IN ('queued','uncertain')
                    AND (pod_uid=$3 OR lease_until IS NULL OR lease_until<=clock_timestamp())
                    ORDER BY COALESCE(lease_until,created_at),publication_id
                    LIMIT 1 FOR UPDATE"
                ),
                &[&workspace, &repository, &uid],
            )
            .await?;
        let Some(pending) = next else { return Ok(None) };
        pending
    };
    let run = row(&selected)?;
    if expire(tx, &run).await? {
        return Ok(None);
    }
    let id = &run.command.publication_id;
    if run.state == "queued" {
        tx.execute(
            "UPDATE workflow_task_publications SET state='claimed',pod_uid=$2 WHERE publication_id=$1",
            &[id,&uid],
        ).await?;
        update(tx, &run.command, "publication_claimed").await?;
    } else {
        if run.pod_uid != uid {
            let transferred = tx
                .execute(
                    "UPDATE workflow_task_publications SET generation=generation+1,pod_uid=$2
                 WHERE publication_id=$1 AND lease_until<=clock_timestamp()",
                    &[id, &uid],
                )
                .await?;
            if transferred == 0 {
                return Ok(None);
            }
        }
        // A subsequent poll after BeginCreate is a recovery even when the
        // publisher process kept its Pod ID. It can never obtain another permit.
        if run.state == "creating" {
            tx.execute(
                "UPDATE workflow_task_publications SET state='uncertain' WHERE publication_id=$1",
                &[id],
            )
            .await?;
            update(tx, &run.command, "publication_create_uncertain").await?;
        }
    }
    renew(tx, id).await?;
    Ok(Some(by_id(tx, id).await?))
}
async fn prepared(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    commit: &str,
    tree: &str,
) -> Result<(), StoreError> {
    if !matches!(run.state.as_str(), "claimed" | "prepared") {
        return Err(StoreError::TaskExecutionConflict);
    }
    if !oid(commit) || !oid(tree) {
        return Err(StoreError::InvalidInput("publication_commit"));
    }
    if !run.commit_sha.is_empty() {
        if run.commit_sha != commit || run.tree_sha != tree {
            return Err(StoreError::TaskExecutionConflict);
        }
        return Ok(());
    }
    if run.state != "claimed" {
        return Err(StoreError::TaskExecutionConflict);
    }
    tx.execute("UPDATE workflow_task_publications SET state='prepared',commit_sha=$2,tree_sha=$3 WHERE publication_id=$1",&[&run.command.publication_id,&commit,&tree]).await?;
    update(tx, &run.command, "publication_commit_prepared").await?;
    Ok(())
}
async fn report(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    outcome: &PublicationOutcome,
) -> Result<(), StoreError> {
    if !outcome.validate(&run.command, &run.commit_sha) {
        return Err(StoreError::InvalidInput("publication_outcome"));
    }
    if matches!(outcome.state.as_str(), "draft" | "uncertain")
        && !matches!(run.state.as_str(), "creating" | "uncertain")
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let rechecking = run.state == "uncertain"
        && run.command.revision_target.is_some()
        && run.outcome.as_ref().is_some_and(|o| {
            o.state == "blocked" && o.safe_reason == "publication_identity_conflict"
        });
    if rechecking && run.outcome.as_ref() == Some(outcome) {
        tx.execute(
            "UPDATE workflow_task_publications SET state='blocked' WHERE publication_id=$1",
            &[&run.command.publication_id],
        )
        .await?;
        update(tx, &run.command, "publication_result_retained").await?;
        return Ok(());
    }
    if outcome.state == "blocked" && matches!(run.state.as_str(), "creating" | "uncertain") {
        return Err(StoreError::TaskExecutionConflict);
    }
    if let Some(retained) = &run.outcome {
        if retained == outcome {
            return Ok(());
        }
        if (retained.state != "uncertain" && !rechecking) || outcome.state != "draft" {
            return Err(StoreError::TaskExecutionConflict);
        }
    }
    retain_history(tx, run, outcome).await?;
    tx.execute(
        "UPDATE workflow_task_publications SET state=$2,outcome=$3 WHERE publication_id=$1",
        &[
            &run.command.publication_id,
            &outcome.state,
            &encode(outcome)?,
        ],
    )
    .await?;
    update(tx, &run.command, "publication_result_retained").await?;
    Ok(())
}

async fn expire(tx: &Transaction<'_>, run: &PublicationRun) -> Result<bool, StoreError> {
    if !matches!(run.state.as_str(), "queued" | "claimed" | "prepared") {
        return Ok(false);
    }
    let now: i64 = tx
        .query_one("SELECT workflow_ts_seconds(clock_timestamp())", &[])
        .await?
        .get(0);
    if now <= run.command.deadline_seconds {
        return Ok(false);
    }
    let outcome = PublicationOutcome {
        state: "blocked".into(),
        safe_reason: "publication_expired".into(),
        commit_sha: run.commit_sha.clone(),
        ..Default::default()
    };
    retain_history(tx, run, &outcome).await?;
    tx.execute(
        "UPDATE workflow_task_publications SET state='blocked',outcome=$2 WHERE publication_id=$1",
        &[&run.command.publication_id, &encode(&outcome)?],
    )
    .await?;
    update(tx, &run.command, "publication_expired").await?;
    Ok(true)
}

fn require_owner(
    run: &PublicationRun,
    binding: (&str, &str),
    generation: u64,
    uid: &str,
) -> Result<(), StoreError> {
    let (workspace, repository) = binding;
    if run.command.workspace_id != workspace
        || run.command.repository != repository
        || run.generation != generation
        || run.pod_uid != uid
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    Ok(())
}

async fn retain_history(
    tx: &Transaction<'_>,
    run: &PublicationRun,
    outcome: &PublicationOutcome,
) -> Result<(), StoreError> {
    let bytes = encode(outcome)?;
    let hash = ayni_orchestrator_events::task_execution::digest(&bytes);
    let count: i64 = tx
        .query_one(
            "SELECT count(*) FROM workflow_task_publication_reports WHERE publication_id=$1",
            &[&run.command.publication_id],
        )
        .await?
        .get(0);
    if count >= 2 {
        return Err(StoreError::TaskExecutionConflict);
    }
    let ordinal = i16::try_from(count + 1).map_err(|_| StoreError::CorruptState)?;
    let generation = i64::try_from(run.generation).map_err(|_| StoreError::CorruptState)?;
    tx.execute("INSERT INTO workflow_task_publication_reports(publication_id,ordinal,report_digest,outcome,generation,pod_uid) VALUES($1,$2,$3,$4,$5,$6)",&[&run.command.publication_id,&ordinal,&hash,&bytes,&generation,&run.pod_uid]).await?;
    Ok(())
}
