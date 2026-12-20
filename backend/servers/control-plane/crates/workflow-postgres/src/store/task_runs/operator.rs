use super::{
    PlanScope, RunReceipt, StoreError, TaskCommand, Transaction, WorkflowStore, decode, encode,
    lock, read, support, update,
};
use crate::{
    execution::{ExecutionInputs, ReviewedRuntime, TaskExecutionPreparation},
    model::AgentConfiguration,
    plans::PlanTaskSpecification,
};
use ayni_orchestrator_events::task_execution::{EngineeringGrant, MAX_SOURCE_PACK, digest};
impl WorkflowStore {
    /// Check the provider before reading repository blobs for a coding review.
    /// # Errors
    /// Rejects missing scope or a provider that cannot support reviewed repairs.
    pub async fn task_review_configuration(
        &self,
        scope: PlanScope<'_>,
        spec: &PlanTaskSpecification,
    ) -> Result<AgentConfiguration, StoreError> {
        let config = self
            .get_scoped_agent_configuration(scope.workspace, scope.project, "")
            .await?;
        if spec.engineering.is_some() {
            let active = if config.connection_id.is_empty() {
                None
            } else {
                match self.connection_settings(&config.connection_id).await {
                    Ok((c, _))
                        if c.enabled
                            && c.status == "ready"
                            && c.capability == "llm"
                            && c.provider == "openai" =>
                    {
                        Some(c.active_credential_revision)
                    }
                    Ok(_) | Err(StoreError::NotFound) => None,
                    Err(e) => return Err(e),
                }
            };
            provider_revision(spec, &config.provider, &config.connection_id, active)?;
        }
        Ok(config)
    }

    /// Authorize exactly one frozen task dispatch; transport is a retained supervisor queue.
    /// # Errors
    /// Rejects changed retry bytes, wrong origin, missing preparation, capacity or repeated start.
    pub async fn start_task_execution(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
        pack: &[u8],
    ) -> Result<RunReceipt, StoreError> {
        self.enqueue(scope, task, attempt, key, pack, None).await
    }

    /// Queue the exact reviewed source and runtime after rechecking project membership.
    ///
    /// # Errors
    /// Rejects stale runtime selection, conflicting receipt keys, or unavailable capacity.
    pub async fn start_reviewed_task_execution(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
        pack: &[u8],
        runtime: &ReviewedRuntime,
    ) -> Result<RunReceipt, StoreError> {
        runtime.validate()?;
        self.enqueue(scope, task, attempt, key, pack, Some(runtime))
            .await
    }

    async fn enqueue(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
        pack: &[u8],
        runtime: Option<&ReviewedRuntime>,
    ) -> Result<RunReceipt, StoreError> {
        command_input(scope, task, attempt, key)?;
        if pack.is_empty() || pack.len() > MAX_SOURCE_PACK {
            return Err(StoreError::InvalidInput("source_pack"));
        }
        // The helper supplies request bytes. The reviewed RPC generates them from an
        // immutable commit, for which two valid Git pack encodings may differ.
        let hash = runtime.map_or_else(
            || {
                support::request_digest(
                    "StartTaskExecution",
                    &[task.as_bytes(), attempt.as_bytes(), pack],
                )
            },
            |runtime| {
                support::request_digest(
                    "StartReviewedTask",
                    &[
                        task.as_bytes(),
                        attempt.as_bytes(),
                        runtime.repository_id.as_bytes(),
                        runtime.preparation_id.as_bytes(),
                    ],
                )
            },
        );
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        support::conversation(&tx, scope.workspace, scope.project, scope.conversation).await?;
        if let Some(receipt) = receipt(&tx, scope, "StartTaskExecution", key, &hash).await? {
            tx.commit().await?;
            driver.abort();
            return Ok(receipt);
        }
        let command = build_command(&tx, scope, task, attempt, pack, runtime).await?;
        if tx
            .query_opt(
                "SELECT 1 FROM workflow_task_runs WHERE attempt_id=$1",
                &[&attempt],
            )
            .await?
            .is_some()
        {
            return Err(StoreError::TaskExecutionConflict);
        }
        let pending: i64 = tx
            .query_one(
                "SELECT count(*) FROM workflow_task_runs WHERE state='queued'",
                &[],
            )
            .await?
            .get(0);
        if pending >= 32 {
            return Err(StoreError::Capacity("task_dispatch"));
        }
        tx.execute("INSERT INTO workflow_task_runs (attempt_id,task_id,workspace_id,project_id,conversation_id,command,source_pack,state) VALUES ($1,$2,$3,$4,$5,$6,$7,'queued')",&[&attempt,&task,&scope.workspace,&scope.project,&scope.conversation,&encode(&command)?,&pack]).await?;
        let result = retain(
            &tx,
            scope,
            task,
            attempt,
            "StartTaskExecution",
            key,
            &hash,
            "task_queued",
        )
        .await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Fence reports immediately; release its occupied slot only after workload stop confirmation.
    /// # Errors
    /// Rejects wrong origin, conflicting retry bytes and terminal attempts.
    pub async fn cancel_task_execution(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
    ) -> Result<RunReceipt, StoreError> {
        command_input(scope, task, attempt, key)?;
        let hash = support::request_digest(
            "CancelTaskExecution",
            &[task.as_bytes(), attempt.as_bytes()],
        );
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        support::conversation(&tx, scope.workspace, scope.project, scope.conversation).await?;
        if let Some(receipt) = receipt(&tx, scope, "CancelTaskExecution", key, &hash).await? {
            tx.commit().await?;
            driver.abort();
            return Ok(receipt);
        }
        let run = read(&tx, scope, task, attempt).await?;
        let state = match run.state.as_str() {
            "queued" => "cancelled",
            "claimed" | "reporting" => "cancelling",
            _ => return Err(StoreError::TaskExecutionConflict),
        };
        tx.execute("UPDATE workflow_task_runs SET state=$2,generation=generation+1,reconciled_at='-infinity',provider_state=CASE WHEN provider_state='sending' THEN 'uncertain' ELSE provider_state END WHERE attempt_id=$1",&[&attempt,&state]).await?;
        let result = retain(
            &tx,
            scope,
            task,
            attempt,
            "CancelTaskExecution",
            key,
            &hash,
            "task_cancellation_requested",
        )
        .await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
}
fn command_input(
    scope: PlanScope<'_>,
    task: &str,
    attempt: &str,
    key: &str,
) -> Result<(), StoreError> {
    support::validate_scope(scope.workspace, scope.project, scope.conversation)?;
    support::validate_id(task, "task_id")?;
    support::validate_id(attempt, "attempt_id")?;
    support::validate_key(key)
}
async fn receipt(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    method: &str,
    key: &str,
    hash: &[u8; 32],
) -> Result<Option<RunReceipt>, StoreError> {
    tx.query_opt("SELECT request_digest,command_id,attempt_id,conversation_revision,resume_cursor FROM workflow_task_run_receipts WHERE conversation_id=$1 AND method=$2 AND idempotency_key=$3",&[&scope.conversation,&method,&key]).await?.map(|row|{support::ensure_digest(&row.get::<_,Vec<u8>>(0),hash)?;Ok(RunReceipt{command_id:row.get(1),attempt_id:row.get(2),conversation_revision:support::unsigned(row.get(3))?,resume_cursor:row.get(4)})}).transpose()
}
#[allow(
    clippy::too_many_arguments,
    reason = "one scoped receipt binds method, key, digest and exact observation"
)]
async fn retain(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    task: &str,
    attempt: &str,
    method: &str,
    key: &str,
    hash: &[u8],
    reason: &str,
) -> Result<RunReceipt, StoreError> {
    let (revision, cursor) = update(tx, scope, task, attempt, reason).await?;
    let command = support::new_id();
    let signed = i64::try_from(revision).map_err(|_| StoreError::CorruptState)?;
    tx.execute("INSERT INTO workflow_task_run_receipts (command_id,conversation_id,method,idempotency_key,request_digest,attempt_id,conversation_revision,resume_cursor) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",&[&command,&scope.conversation,&method,&key,&hash,&attempt,&signed,&cursor]).await?;
    Ok(RunReceipt {
        command_id: command,
        attempt_id: attempt.to_owned(),
        conversation_revision: revision,
        resume_cursor: cursor,
    })
}
fn provider_revision(
    spec: &PlanTaskSpecification,
    provider: &str,
    connection: &str,
    active: Option<String>,
) -> Result<String, StoreError> {
    let revision = if connection.is_empty() {
        String::new()
    } else {
        active
            .filter(|r| !r.is_empty())
            .ok_or(StoreError::InvalidInput("provider_connection"))?
    };
    if spec.engineering.is_some() && !EngineeringGrant::supports_provider(provider, &revision) {
        return Err(StoreError::InvalidInput("provider_connection"));
    }
    Ok(revision)
}

async fn build_command(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    task: &str,
    attempt: &str,
    pack: &[u8],
    runtime: Option<&ReviewedRuntime>,
) -> Result<TaskCommand, StoreError> {
    let row = tx
        .query_opt(
            "SELECT a.inputs, a.configuration_revision_id, t.plan_id, t.version_id,
                    t.content_digest, t.approval_id, t.specification, c.instructions,
                    c.provider, c.model, c.max_input_tokens, c.max_output_tokens, p.goal,
                    c.connection_id, pc.active_credential_revision, prep.result AS preparation
             FROM workflow_task_attempts a
             JOIN workflow_task_preparations prep ON prep.command_id=a.preparation_command_id
             JOIN workflow_tasks t ON t.id=a.task_id
             JOIN workflow_agent_configurations c
               ON c.workspace_id=a.workspace_id AND c.revision_id=a.configuration_revision_id
             LEFT JOIN workflow_connections pc ON pc.id=c.connection_id AND pc.enabled
               AND pc.status='ready' AND pc.provider='openai' AND pc.capability='llm'
             JOIN workflow_projects p ON p.workspace_id=a.workspace_id AND p.id=a.project_id
             WHERE a.workspace_id=$1 AND a.project_id=$2 AND a.conversation_id=$3
               AND a.task_id=$4 AND a.id=$5",
            &[
                &scope.workspace,
                &scope.project,
                &scope.conversation,
                &task,
                &attempt,
            ],
        )
        .await?
        .ok_or(StoreError::NotFound)?;
    let inputs: ExecutionInputs = decode(row.get("inputs"))?;
    let spec: PlanTaskSpecification = decode(row.get("specification"))?;
    let provider_credential_revision = provider_revision(
        &spec,
        row.get("provider"),
        row.get("connection_id"),
        row.get("active_credential_revision"),
    )?;
    let preparation: TaskExecutionPreparation = decode(row.get("preparation"))?;
    if !preparation.reviewed_goal_digest.is_empty()
        && preparation.reviewed_goal_digest != digest(row.get::<_, &str>("goal").as_bytes())
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    // Validate the immutable revision target before locking repository membership.
    let revision_target = crate::store::publications::revision_target(
        tx,
        scope,
        &inputs.repository,
        &inputs.source_ref,
    )
    .await?;
    let runtime_preparation_id = runtime_binding(
        tx,
        scope,
        row.get("plan_id"),
        &inputs,
        &preparation,
        runtime,
    )
    .await?;
    Ok(TaskCommand {
        engineering: spec.engineering,
        revision_target,
        runtime_preparation_id,
        provider_credential_revision,
        attempt_id: attempt.to_owned(),
        task_id: task.to_owned(),
        workspace_id: scope.workspace.to_owned(),
        project_id: scope.project.to_owned(),
        conversation_id: scope.conversation.to_owned(),
        plan_id: row.get("plan_id"),
        version_id: row.get("version_id"),
        content_digest: row.get("content_digest"),
        approval_id: row.get("approval_id"),
        configuration_revision_id: row.get("configuration_revision_id"),
        generation: 1,
        repository: inputs.repository,
        source_commit: inputs.source_commit,
        source_paths: spec.source_paths,
        source_pack_digest: digest(pack),
        lock_digest: inputs.lock_digest,
        runtime_image: inputs.runtime_image,
        max_seconds: inputs.max_seconds,
        max_tokens: inputs.max_tokens,
        objective: spec.objective,
        project_goal: row.get("goal"),
        scope: spec.scope,
        out_of_scope: spec.out_of_scope,
        acceptance_criteria: spec.acceptance_criteria,
        execution_limits: spec.execution_limits,
        instructions: row.get("instructions"),
        provider: row.get("provider"),
        model: row.get("model"),
        max_input_tokens: support::unsigned(row.get("max_input_tokens"))?,
        max_output_tokens: support::unsigned(row.get("max_output_tokens"))?,
        recovery: None,
    })
}

async fn runtime_binding(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    plan: &str,
    inputs: &ExecutionInputs,
    preparation: &TaskExecutionPreparation,
    reviewed: Option<&ReviewedRuntime>,
) -> Result<String, StoreError> {
    if preparation.reviewed_runtime.is_some() && preparation.reviewed_runtime.as_ref() != reviewed {
        return Err(StoreError::TaskExecutionConflict);
    }
    let selected = crate::store::runtime_preparations::task_runtime(
        tx,
        scope,
        &inputs.repository,
        &inputs.runtime_image,
        &inputs.lock_digest,
    )
    .await?;
    if reviewed.is_some() && selected.as_ref() != reviewed {
        return Err(StoreError::TaskExecutionConflict);
    }
    // Even the trusted helper must resolve to the original catalog entry.
    // The same URL can point at a different installation after re-onboarding.
    if let Some(origin) = crate::store::research::plan_snapshot(tx, scope, plan).await?
        && selected
            .as_ref()
            .is_none_or(|runtime| runtime.repository_id != origin.repository_id)
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    Ok(selected
        .map(|runtime| runtime.preparation_id)
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engineering_review_and_dispatch_require_the_same_provider_binding() {
        let task = PlanTaskSpecification {
            engineering: Some(EngineeringGrant::default()),
            ..Default::default()
        };
        for (provider, connection, revision) in [
            ("openai", "", None),
            ("openai", "", Some("retained")),
            ("openai", "connection", None),
            ("openai", "connection", Some("")),
            ("anthropic", "", None),
            ("anthropic", "connection", Some("retained")),
        ] {
            assert!(matches!(
                provider_revision(&task, provider, connection, revision.map(String::from)),
                Err(StoreError::InvalidInput("provider_connection"))
            ));
        }
        assert_eq!(
            provider_revision(&task, "openai", "connection", Some("retained".into()))
                .as_deref()
                .ok(),
            Some("retained")
        );
        assert_eq!(
            provider_revision(&task, "scripted", "", None)
                .as_deref()
                .ok(),
            Some("")
        );
        for provider in ["openai", "anthropic"] {
            let legacy = PlanTaskSpecification::default();
            assert_eq!(
                provider_revision(&legacy, provider, "", None)
                    .as_deref()
                    .ok(),
                Some("")
            );
        }
    }
}
