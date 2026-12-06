use super::{
    ExecutionInputs, GenericClient, PlanScope, ReviewedRuntime, StoreError,
    TaskExecutionPreparation, WorkflowStore, decode, support, validate_inputs,
};
use crate::execution::ReviewedTaskReceipt;

impl ReviewedRuntime {
    pub(in crate::store) fn validate(&self) -> Result<(), StoreError> {
        support::validate_id(&self.repository_id, "repository_id")?;
        support::validate_id(&self.preparation_id, "preparation_id")
    }
}

pub(super) fn request(
    scope: PlanScope<'_>,
    key: &str,
    task: &str,
    inputs: &ExecutionInputs,
    runtime: Option<&ReviewedRuntime>,
) -> Result<(Vec<u8>, [u8; 32]), StoreError> {
    support::validate_scope(scope.workspace, scope.project, scope.conversation)?;
    support::validate_key(key)?;
    support::validate_id(task, "task_id")?;
    validate_inputs(inputs)?;
    if let Some(runtime) = runtime {
        runtime.validate()?;
    }
    let bytes = serde_json::to_vec(inputs).map_err(|_| StoreError::CorruptState)?;
    let digest = support::request_digest(
        "PrepareTaskExecution",
        &[
            scope.workspace.as_bytes(),
            scope.project.as_bytes(),
            scope.conversation.as_bytes(),
            task.as_bytes(),
            &bytes,
        ],
    );
    Ok((bytes, digest))
}

pub(super) async fn retained(
    client: &(impl GenericClient + Sync),
    scope: PlanScope<'_>,
    key: &str,
    digest: &[u8; 32],
    runtime: Option<&ReviewedRuntime>,
) -> Result<Option<TaskExecutionPreparation>, StoreError> {
    let Some(row) = client
        .query_opt(
            "SELECT request_digest,result FROM workflow_task_preparations
             WHERE workspace_id=$1 AND project_id=$2 AND conversation_id=$3 AND idempotency_key=$4",
            &[&scope.workspace, &scope.project, &scope.conversation, &key],
        )
        .await?
    else {
        return Ok(None);
    };
    support::ensure_digest(row.get(0), digest)?;
    let preparation = decode(row.get(1))?;
    if preparation.reviewed_runtime.is_some() && preparation.reviewed_runtime.as_ref() != runtime {
        return Err(StoreError::IdempotencyConflict);
    }
    Ok(Some(preparation))
}

impl WorkflowStore {
    /// Look up the original reviewed start without consulting a mutable branch or selection.
    ///
    /// # Errors
    /// Rejects invalid scope, conflicting retries and unavailable or corrupt retained state.
    pub async fn reviewed_task_preparation(
        &self,
        scope: PlanScope<'_>,
        key: &str,
        task: &str,
        inputs: &ExecutionInputs,
        runtime: &ReviewedRuntime,
    ) -> Result<Option<ReviewedTaskReceipt>, StoreError> {
        let (_, digest) = request(scope, key, task, inputs, Some(runtime))?;
        let (client, driver) = crate::connect(&self.database_url).await?;
        let Some(preparation) = retained(&client, scope, key, &digest, Some(runtime)).await? else {
            return Ok(None);
        };
        let bound = preparation.reviewed_runtime.is_some();
        if preparation.attempt_id.is_empty() {
            return Ok(bound.then_some(ReviewedTaskReceipt::Complete(preparation)));
        }
        // Historical receipts only acquired a runtime ID when the run was queued. Prove its
        // original repository through the immutable operation before replaying without review.
        let row = client
            .query_opt(
                "WITH started AS (
                    SELECT CASE WHEN NOT $6 THEN
                        NULLIF(convert_from(command, 'UTF8')::jsonb->>'runtime_preparation_id', '')
                    END AS runtime_id
                    FROM workflow_task_runs
                    WHERE workspace_id=$1 AND project_id=$2 AND conversation_id=$3
                      AND task_id=$4 AND attempt_id=$5
                 )
                 SELECT CASE WHEN $6 THEN true
                             WHEN started.runtime_id <> $7 THEN false
                             ELSE p.repository_id = $8 END
                 FROM started
                 LEFT JOIN workflow_runtime_preparations p ON p.id=started.runtime_id",
                &[
                    &scope.workspace,
                    &scope.project,
                    &scope.conversation,
                    &task,
                    &preparation.attempt_id,
                    &bound,
                    &runtime.preparation_id,
                    &runtime.repository_id,
                ],
            )
            .await?;
        driver.abort();
        match row {
            None if bound => Ok(Some(ReviewedTaskReceipt::Pending(preparation))),
            Some(row) => match row.get::<_, Option<bool>>(0) {
                Some(true) => Ok(Some(ReviewedTaskReceipt::Complete(preparation))),
                Some(false) => Err(StoreError::IdempotencyConflict),
                None => Ok(None),
            },
            None => Ok(None),
        }
    }
}
