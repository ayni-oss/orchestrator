use super::{
    SELECT_RUN, StoreError, TaskRun, Transaction, WorkflowStore, encode, lock, origin, run_row,
    support, update,
};
use ayni_orchestrator_events::{
    execution_diagnostics::{Diagnostic, Kind},
    task_execution::{SupervisorRequest, WorkerRequest, WorkerResponse},
    task_quality::{MAX_QUALITY_OUTCOME_BYTES, QualityOutcome, snapshot_digest},
};
impl WorkflowStore {
    /// Deliver kubelet pull access to the trusted supervisor for one claimed task.
    /// # Errors
    /// Requires a live generation, Pod UID, workspace membership and verified image.
    pub async fn task_image_pull_config(
        &self,
        attempt: &str,
        generation: u64,
        uid: &str,
    ) -> Result<String, StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let run = by_id(&tx, attempt).await?;
        if run.generation != generation
            || uid.is_empty()
            || uid != run.pod_uid
            || !matches!(run.state.as_str(), "claimed" | "reporting")
        {
            return Err(StoreError::TaskExecutionConflict);
        }
        within_deadline(&tx, attempt).await?;
        let config =
            crate::store::runtime_preparations::task_pull_config(&tx, &run.command).await?;
        tx.commit().await?;
        driver.abort();
        Ok(config)
    }
    /// Resolve a bound provider connection inside the control plane before dispatch.
    /// # Errors
    /// Rejects unowned, expired, disabled and previously sent requests.
    pub async fn task_provider_inputs(
        &self,
        attempt: &str,
        generation: u64,
        uid: &str,
    ) -> Result<
        (
            ayni_orchestrator_events::task_execution::TaskCommand,
            String,
        ),
        StoreError,
    > {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let run = by_id(&tx, attempt).await?;
        require_current(&run, generation)?;
        within_deadline(&tx, attempt).await?;
        let c = run.command;
        if uid.is_empty()
            || uid != run.pod_uid
            || run.provider_state != "not_started"
            || c.provider != "openai"
            || c.provider_credential_revision.is_empty()
        {
            return Err(StoreError::TaskExecutionConflict);
        }
        let row = tx.query_opt(
            "SELECT k.value FROM workflow_agent_configurations a
             JOIN workflow_connections p ON p.id=a.connection_id AND p.enabled AND p.provider='openai' AND p.capability='llm'
             JOIN workflow_connection_credentials k ON k.connection_id=p.id
             WHERE a.workspace_id=$1 AND a.revision_id=$2 AND k.revision_id=$3",
            &[&c.workspace_id, &c.configuration_revision_id, &c.provider_credential_revision],
        ).await?.ok_or(StoreError::TaskExecutionConflict)?;
        tx.commit().await?;
        driver.abort();
        Ok((c, row.get(0)))
    }
    /// Poll or reconcile one task using the trusted supervisor identity.
    /// # Errors
    /// Rejects stale workload identity, wrong generation or corrupt retained commands.
    pub async fn task_supervisor(
        &self,
        request: &SupervisorRequest,
    ) -> Result<Option<TaskRun>, StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        let result = match request {
            SupervisorRequest::Poll => poll(&tx).await?,
            SupervisorRequest::Observe {
                attempt_id,
                generation,
                pod_uid,
            } => observe(&tx, attempt_id, *generation, pod_uid).await?,
            SupervisorRequest::Stopped {
                attempt_id,
                generation,
                pod_uid,
            } => stopped(&tx, attempt_id, *generation, pod_uid).await?,
        };
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Worker capability is scoped by the HTTP boundary to one attempt, generation and Pod UID.
    /// # Errors
    /// Rejects fenced, expired or unauthorized work and conflicting result replay.
    pub async fn task_worker(
        &self,
        attempt: &str,
        generation: u64,
        pod_uid: &str,
        request: &WorkerRequest,
    ) -> Result<WorkerResponse, StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        let run = by_id(&tx, attempt).await?;
        if run.generation != generation || run.pod_uid.is_empty() || run.pod_uid != pod_uid {
            return Err(StoreError::TaskExecutionConflict);
        }
        let mut response = WorkerResponse::default();
        match request {
            WorkerRequest::Input => {
                require_current(&run, generation)?;
                within_deadline(&tx, attempt).await?;
                response.command = Some(run.command);
                response.source_pack = tx
                    .query_one(
                        "SELECT source_pack FROM workflow_task_runs WHERE attempt_id=$1",
                        &[&attempt],
                    )
                    .await?
                    .get(0);
            }
            WorkerRequest::Sending { request_digest } => {
                require_current(&run, generation)?;
                validate_dispatch(&run.command, request_digest)?;
                response.authorized=tx.execute("UPDATE workflow_task_runs SET provider_state='sending',request_digest=$2 WHERE attempt_id=$1 AND provider_state='not_started' AND deadline_at>clock_timestamp()",&[&attempt,&request_digest]).await?==1;
            }
            WorkerRequest::ProbeReport { results } => {
                if run.command.engineering.is_none()
                    || run.quality.is_none()
                    || run.state != "reporting"
                {
                    return Err(StoreError::TaskExecutionConflict);
                }
                within_deadline(&tx, attempt).await?;
                crate::store::engineering::report(&tx, attempt, results).await?;
                response.authorized = true;
            }
            WorkerRequest::QualityReport { outcome } => {
                retain_quality_report(&tx, &run, attempt, outcome).await?;
                let mut diagnostic =
                    Diagnostic::new(Kind::Task, attempt, generation, "quality", "stage_report");
                diagnostic.pod_uid = pod_uid.into();
                diagnostic.outcome.clone_from(&outcome.state);
                diagnostic.reason.clone_from(&outcome.safe_reason);
                diagnostic.exit_code = outcome.exit_code;
                crate::store::execution_diagnostics::append(&tx, &diagnostic).await?;
                response.authorized = true;
            }
            WorkerRequest::Report { outcome } => {
                retain_worker_report(&tx, &run, attempt, outcome).await?;
                let mut diagnostic =
                    Diagnostic::new(Kind::Task, attempt, generation, "coding", "stage_report");
                diagnostic.pod_uid = pod_uid.into();
                diagnostic.outcome.clone_from(&outcome.state);
                diagnostic.reason.clone_from(&outcome.safe_reason);
                crate::store::execution_diagnostics::append(&tx, &diagnostic).await?;
                response.authorized = true;
            }
        }
        tx.commit().await?;
        driver.abort();
        Ok(response)
    }
}
async fn by_id(tx: &Transaction<'_>, attempt: &str) -> Result<TaskRun, StoreError> {
    support::validate_id(attempt, "attempt_id")?;
    let row = tx
        .query_opt(
            &format!("{SELECT_RUN} WHERE attempt_id=$1 FOR UPDATE"),
            &[&attempt],
        )
        .await?
        .ok_or(StoreError::NotFound)?;
    run_row(&row)
}
fn validate_dispatch(command: &super::TaskCommand, request_digest: &str) -> Result<(), StoreError> {
    if !command.provider_supported() {
        return Err(StoreError::InvalidInput("provider_connection"));
    }
    if request_digest.len() != 71 || !request_digest.starts_with("sha256:") {
        return Err(StoreError::InvalidInput("request_digest"));
    }
    Ok(())
}

fn require_current(run: &TaskRun, generation: u64) -> Result<(), StoreError> {
    if run.generation == generation && run.state == "claimed" {
        Ok(())
    } else {
        Err(StoreError::TaskExecutionConflict)
    }
}
async fn poll(tx: &Transaction<'_>) -> Result<Option<TaskRun>, StoreError> {
    // Cancellation/deadline reconciliation precedes admission so occupied slots are
    // never reused while an old workload may still run. PostgreSQL's advisory lock
    // serializes allocation across supervisor replicas, not the task execution itself.
    let urgent = tx.query_opt(
        &format!("{SELECT_RUN} WHERE state IN ('claimed','reporting','cancelling') AND ((state='cancelling' AND reconciled_at<clock_timestamp()-interval '2 seconds') OR (state<>'cancelling' AND deadline_at<=clock_timestamp())) ORDER BY reconciled_at,attempt_id LIMIT 1 FOR UPDATE"), &[],
    ).await?;
    if let Some(row) = urgent {
        let run = run_row(&row)?;
        if run.state != "cancelling" {
            tx.execute("UPDATE workflow_task_runs SET state='cancelling',generation=generation+1,provider_state=CASE WHEN provider_state='sending' THEN 'uncertain' ELSE provider_state END WHERE attempt_id=$1", &[&run.command.attempt_id]).await?;
            update(
                tx,
                origin(&run.command),
                &run.command.task_id,
                &run.command.attempt_id,
                "task_deadline_exceeded",
            )
            .await?;
        }
        return reconcile_selected(tx, &run.command.attempt_id).await;
    }
    let active: i64 = tx.query_one(
        "SELECT count(*) FROM workflow_task_runs WHERE state IN ('claimed','reporting','cancelling')", &[],
    ).await?.get(0);
    // The local Docker Desktop environment runs a single coding task at a time. Each
    // task has its own retained source and Pod/worktree; no repository checkout
    // or provider request identity is shared between these slots.
    let capacity = if std::env::var("ORCHESTRATOR_SERIAL_TASK_EXECUTION").as_deref() == Ok("true") {
        1
    } else {
        4
    };
    if active < capacity
        && let Some(row) = tx.query_opt(
            &format!("{SELECT_RUN} WHERE state='queued' ORDER BY created_at,attempt_id LIMIT 1 FOR UPDATE"), &[],
        ).await? {
            let run = run_row(&row)?;
            tx.execute("UPDATE workflow_task_runs SET state='claimed',deadline_at=clock_timestamp()+make_interval(secs=>$2) WHERE attempt_id=$1", &[&run.command.attempt_id,&f64::from(run.command.max_seconds)]).await?;
            update(tx, origin(&run.command), &run.command.task_id, &run.command.attempt_id, "task_claimed").await?;
            return reconcile_selected(tx, &run.command.attempt_id).await;
    }
    // Fair rotation ensures a long-running or unreachable Pod cannot prevent
    // observation and cleanup of another active attempt.
    let Some(row) = tx.query_opt(
        &format!("{SELECT_RUN} WHERE state IN ('claimed','reporting','cancelling') ORDER BY reconciled_at,attempt_id LIMIT 1 FOR UPDATE"), &[],
    ).await? else { return Ok(None); };
    let run = run_row(&row)?;
    reconcile_selected(tx, &run.command.attempt_id).await
}

async fn reconcile_selected(
    tx: &Transaction<'_>,
    attempt: &str,
) -> Result<Option<TaskRun>, StoreError> {
    tx.execute(
        "UPDATE workflow_task_runs SET reconciled_at=clock_timestamp() WHERE attempt_id=$1",
        &[&attempt],
    )
    .await?;
    Ok(Some(by_id(tx, attempt).await?))
}

async fn within_deadline(tx: &Transaction<'_>, attempt: &str) -> Result<(), StoreError> {
    let within: bool = tx
        .query_one(
            "SELECT deadline_at>clock_timestamp() FROM workflow_task_runs WHERE attempt_id=$1",
            &[&attempt],
        )
        .await?
        .get(0);
    if within {
        Ok(())
    } else {
        Err(StoreError::TaskExecutionConflict)
    }
}

async fn retain_worker_report(
    tx: &Transaction<'_>,
    run: &TaskRun,
    attempt: &str,
    outcome: &ayni_orchestrator_events::task_execution::TaskOutcome,
) -> Result<(), StoreError> {
    if !outcome.validate() {
        return Err(StoreError::InvalidInput("task_outcome"));
    }
    if let Some(retained) = run.outcome.clone() {
        if retained != *outcome {
            return Err(StoreError::TaskExecutionConflict);
        }
    } else {
        require_current(run, run.generation)?;
        within_deadline(tx, attempt).await?;
        if matches!(run.command.provider.as_str(), "openai" | "anthropic")
            && (outcome.state == "completed" || outcome.recovery_advice.is_some())
            && (run.provider_state != "sending"
                || outcome.request_digest
                    != tx
                        .query_one(
                            "SELECT request_digest FROM workflow_task_runs WHERE attempt_id=$1",
                            &[&attempt],
                        )
                        .await?
                        .get::<_, String>(0))
        {
            return Err(StoreError::TaskExecutionConflict);
        }
        let provider = if outcome.state == "uncertain" {
            "uncertain"
        } else {
            "settled"
        };
        tx.execute("UPDATE workflow_task_runs SET state='reporting',outcome=$2,provider_state=$3 WHERE attempt_id=$1",&[&attempt,&encode(outcome)?,&provider]).await?;
        update(
            tx,
            origin(&run.command),
            &run.command.task_id,
            attempt,
            "task_result_retained",
        )
        .await?;
    }
    Ok(())
}

async fn retain_quality_report(
    tx: &Transaction<'_>,
    run: &TaskRun,
    attempt: &str,
    outcome: &QualityOutcome,
) -> Result<(), StoreError> {
    if !outcome.validate() || encode(outcome)?.len() > MAX_QUALITY_OUTCOME_BYTES {
        return Err(StoreError::InvalidInput("task_quality"));
    }
    let coding = run
        .outcome
        .as_ref()
        .filter(|v| v.state == "completed")
        .ok_or(StoreError::TaskExecutionConflict)?;
    if outcome.snapshot_digest != snapshot_digest(&run.command, coding)
        || outcome.lock_digest != run.command.lock_digest
        || outcome.runtime_image != run.command.runtime_image
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    if let Some(retained) = &run.quality {
        if retained != outcome {
            return Err(StoreError::TaskExecutionConflict);
        }
        return Ok(());
    }
    if run.state != "reporting" {
        return Err(StoreError::TaskExecutionConflict);
    }
    within_deadline(tx, attempt).await?;
    tx.execute(
        "INSERT INTO workflow_task_quality(attempt_id,outcome) VALUES($1,$2)",
        &[&attempt, &encode(outcome)?],
    )
    .await?;
    update(
        tx,
        origin(&run.command),
        &run.command.task_id,
        attempt,
        "task_quality_retained",
    )
    .await?;
    Ok(())
}

async fn observe(
    tx: &Transaction<'_>,
    attempt_id: &str,
    generation: u64,
    pod_uid: &str,
) -> Result<Option<TaskRun>, StoreError> {
    let run = by_id(tx, attempt_id).await?;
    require_current(&run, generation)?;
    // Kubernetes owns Pod UIDs; they are not our UUIDv7 resource IDs.
    let uid = uuid::Uuid::parse_str(pod_uid).map_err(|_| StoreError::InvalidInput("pod_uid"))?;
    if uid.to_string() != pod_uid {
        return Err(StoreError::InvalidInput("pod_uid"));
    }
    if !run.pod_uid.is_empty() && run.pod_uid != pod_uid {
        return Err(StoreError::TaskExecutionConflict);
    }
    tx.execute(
        "UPDATE workflow_task_runs SET pod_uid=$2 WHERE attempt_id=$1",
        &[&attempt_id, &pod_uid],
    )
    .await?;
    Ok(Some(by_id(tx, attempt_id).await?))
}

async fn stopped(
    tx: &Transaction<'_>,
    attempt_id: &str,
    generation: u64,
    pod_uid: &str,
) -> Result<Option<TaskRun>, StoreError> {
    let run = by_id(tx, attempt_id).await?;
    if run.command.generation != generation || run.pod_uid != pod_uid {
        return Err(StoreError::TaskExecutionConflict);
    }
    let state = match run.state.as_str() {
        "cancelling" => "cancelled",
        "reporting" => run
            .outcome
            .as_ref()
            .ok_or(StoreError::CorruptState)?
            .state
            .as_str(),
        "claimed" => "interrupted",
        _ => return Ok(Some(run)),
    };
    if run.outcome.as_ref().is_some_and(|v| v.state == "completed") && run.quality.is_none() {
        let coding = run.outcome.as_ref().ok_or(StoreError::CorruptState)?;
        let quality = QualityOutcome {
            state: "interrupted".into(),
            safe_reason: "quality_interrupted".into(),
            snapshot_digest: snapshot_digest(&run.command, coding),
            lock_digest: run.command.lock_digest.clone(),
            runtime_image: run.command.runtime_image.clone(),
            ..Default::default()
        };
        tx.execute(
            "INSERT INTO workflow_task_quality(attempt_id,outcome) VALUES($1,$2)",
            &[&attempt_id, &encode(&quality)?],
        )
        .await?;
    }
    tx.execute("UPDATE workflow_task_runs SET state=$2,provider_state=CASE WHEN provider_state='sending' THEN 'uncertain' ELSE provider_state END WHERE attempt_id=$1", &[&attempt_id,&state]).await?;
    update(
        tx,
        origin(&run.command),
        &run.command.task_id,
        attempt_id,
        "task_execution_stopped",
    )
    .await?;
    let done = by_id(tx, attempt_id).await?;
    if state == "completed" && done.command.engineering.is_some() {
        Box::pin(crate::store::engineering::repair_after_cleanup(tx, &done)).await?;
    }
    Ok(Some(done))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::task_execution::{EngineeringGrant, TaskCommand, digest};

    #[test]
    fn sending_permit_rechecks_retained_engineering_commands() {
        let mut command = TaskCommand {
            engineering: Some(EngineeringGrant::default()),
            provider: "openai".into(),
            ..Default::default()
        };
        let request = digest(b"request");
        assert!(matches!(
            validate_dispatch(&command, &request),
            Err(StoreError::InvalidInput("provider_connection"))
        ));
        command.provider_credential_revision = "bound".into();
        assert!(validate_dispatch(&command, &request).is_ok());
        assert!(matches!(
            validate_dispatch(&command, ""),
            Err(StoreError::InvalidInput("request_digest"))
        ));
        command.provider = "anthropic".into();
        assert!(validate_dispatch(&command, &request).is_err());
    }
}
