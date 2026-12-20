use super::{
    PlanScope, PublicationCommand, PublicationPreview, PublicationReceipt, SELECT, StoreError,
    Transaction, WorkflowStore, decode, encode, lock, row, support, task_runs, update,
};
use crate::execution::ExecutionInputs;
use ayni_orchestrator_events::{
    task_execution::{TaskCommand, TaskOutcome, digest},
    task_publication::{base_branch, github_repository},
    task_quality::{QualityOutcome, snapshot_digest},
};
use tokio_postgres::{IsolationLevel, Row};

impl WorkflowStore {
    /// Read the canonical destination and evidence without consuming publication authority.
    ///
    /// # Errors
    /// Rejects missing or incorrectly scoped attempts and ineligible evidence.
    pub async fn review_task_publication(
        &self,
        s: PlanScope<'_>,
        task: &str,
        attempt: &str,
    ) -> Result<PublicationPreview, StoreError> {
        task_runs::validate_attempt_scope(s, task, attempt)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let result = build_preview(&tx, self.catalog_publisher, s, task, attempt, None).await;
        tx.commit().await?;
        driver.abort();
        result
    }

    /// Authorize one immutable publication after reviewing exact changes and quality.
    /// # Errors
    /// Rejects wrong scope, changed review evidence, conflicting receipts or ineligible attempts.
    pub async fn start_task_publication(
        &self,
        s: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
        patch: &str,
        quality: &str,
    ) -> Result<PublicationReceipt, StoreError> {
        self.start_reviewed_publication(s, task, attempt, key, (patch, quality, ""))
            .await
    }

    /// Approve exactly the reviewed candidate, destination, bot identity and message.
    /// # Errors
    /// Rejects missing or stale signed reviews. Old acknowledgements retain their original key.
    pub async fn start_reviewed_publication(
        &self,
        s: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
        evidence: (&str, &str, &str),
    ) -> Result<PublicationReceipt, StoreError> {
        let (patch, quality, review) = evidence;
        validate(s, task, attempt, key)?;
        let mut fields = vec![
            task.as_bytes(),
            attempt.as_bytes(),
            patch.as_bytes(),
            quality.as_bytes(),
        ];
        if !review.is_empty() {
            fields.push(review.as_bytes());
        }
        let hash = support::request_digest("StartTaskPublication", &fields);
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        support::conversation(&tx, s.workspace, s.project, s.conversation).await?;
        if let Some(result) = receipt(&tx, s, "StartTaskPublication", key, &hash).await? {
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        let command = build_preview(
            &tx,
            self.catalog_publisher,
            s,
            task,
            attempt,
            Some((patch, quality)),
        )
        .await?
        .command;
        if (command.app.is_some() || !review.is_empty())
            && command
                .review_digest()
                .map_err(|_| StoreError::CorruptState)?
                != review
        {
            return Err(StoreError::TaskExecutionConflict);
        }
        if let Some(record) = tx
            .query_opt(
                &format!("{SELECT} WHERE attempt_id=$1 FOR UPDATE"),
                &[&attempt],
            )
            .await?
        {
            let previous = row(&record)?;
            if !super::can_recheck(
                &previous.state,
                previous.command.revision_target.is_some(),
                &previous.commit_sha,
                previous.outcome.as_ref(),
            ) {
                return Err(StoreError::TaskExecutionConflict);
            }
            // Only observe the original immutable commit and PR again. A consumed state cannot push.
            tx.execute("UPDATE workflow_task_publications SET state='uncertain',generation=generation+1,lease_until=clock_timestamp() WHERE attempt_id=$1",&[&attempt]).await?;
            let result = retain(
                &tx,
                &previous.command,
                "StartTaskPublication",
                key,
                &hash,
                "publication_recheck_requested",
            )
            .await?;
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM workflow_task_publications WHERE state='queued'",
                &[],
            )
            .await?
            .get(0);
        if count >= 32 {
            return Err(StoreError::Capacity("publication_queue"));
        }
        tx.execute("INSERT INTO workflow_task_publications(publication_id,attempt_id,task_id,workspace_id,project_id,conversation_id,repository,command,state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'queued')",&[&command.publication_id,&attempt,&task,&s.workspace,&s.project,&s.conversation,&command.repository,&encode(&command)?]).await?;
        let result = retain(
            &tx,
            &command,
            "StartTaskPublication",
            key,
            &hash,
            "publication_queued",
        )
        .await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
    /// Stop future draft creation before its once-only send permit is consumed.
    /// # Errors
    /// Rejects terminal or possibly externally-created drafts; cancellation can retain a pushed branch.
    pub async fn cancel_task_publication(
        &self,
        s: PlanScope<'_>,
        task: &str,
        attempt: &str,
        key: &str,
    ) -> Result<PublicationReceipt, StoreError> {
        validate(s, task, attempt, key)?;
        let hash = support::request_digest(
            "CancelTaskPublication",
            &[task.as_bytes(), attempt.as_bytes()],
        );
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        lock(&tx).await?;
        support::conversation(&tx, s.workspace, s.project, s.conversation).await?;
        if let Some(result) = receipt(&tx, s, "CancelTaskPublication", key, &hash).await? {
            tx.commit().await?;
            driver.abort();
            return Ok(result);
        }
        let run=row(&tx.query_opt(&format!("{SELECT} WHERE workspace_id=$1 AND project_id=$2 AND conversation_id=$3 AND task_id=$4 AND attempt_id=$5 FOR UPDATE"),&[&s.workspace,&s.project,&s.conversation,&task,&attempt]).await?.ok_or(StoreError::NotFound)?)?;
        if !matches!(run.state.as_str(), "queued" | "claimed" | "prepared") {
            return Err(StoreError::TaskExecutionConflict);
        }
        tx.execute("UPDATE workflow_task_publications SET state='cancelled',generation=generation+1 WHERE publication_id=$1",&[&run.command.publication_id]).await?;
        let result = retain(
            &tx,
            &run.command,
            "CancelTaskPublication",
            key,
            &hash,
            "publication_cancelled_branch_may_exist",
        )
        .await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }
}
fn validate(s: PlanScope<'_>, task: &str, attempt: &str, key: &str) -> Result<(), StoreError> {
    support::validate_scope(s.workspace, s.project, s.conversation)?;
    support::validate_id(task, "task_id")?;
    support::validate_id(attempt, "attempt_id")?;
    support::validate_key(key)
}
async fn receipt(
    tx: &Transaction<'_>,
    s: PlanScope<'_>,
    method: &str,
    key: &str,
    hash: &[u8; 32],
) -> Result<Option<PublicationReceipt>, StoreError> {
    tx.query_opt("SELECT request_digest,result FROM workflow_task_publication_receipts WHERE conversation_id=$1 AND method=$2 AND idempotency_key=$3",&[&s.conversation,&method,&key]).await?.map(|r|{support::ensure_digest(&r.get::<_,Vec<u8>>(0),hash)?;decode(&r.get::<_,Vec<u8>>(1))}).transpose()
}
async fn retain(
    tx: &Transaction<'_>,
    command: &PublicationCommand,
    method: &str,
    key: &str,
    hash: &[u8],
    reason: &str,
) -> Result<PublicationReceipt, StoreError> {
    let (revision, cursor) = update(tx, command, reason).await?;
    let result = PublicationReceipt {
        command_id: support::new_id(),
        publication_id: command.publication_id.clone(),
        attempt_id: command.attempt_id.clone(),
        conversation_revision: revision,
        resume_cursor: cursor,
    };
    tx.execute("INSERT INTO workflow_task_publication_receipts(command_id,conversation_id,method,idempotency_key,request_digest,publication_id,result) VALUES($1,$2,$3,$4,$5,$6,$7)",&[&result.command_id,&command.conversation_id,&method,&key,&hash,&command.publication_id,&encode(&result)?]).await?;
    Ok(result)
}
async fn build_preview(
    tx: &Transaction<'_>,
    publisher: crate::store::CatalogPublisher,
    s: PlanScope<'_>,
    task: &str,
    attempt: &str,
    expected_digests: Option<(&str, &str)>,
) -> Result<PublicationPreview, StoreError> {
    // Admission keeps its existing row lock and requires retained quality.
    // Review can report pending evidence without locking the attempt.
    let lock_reviewed_run = if expected_digests.is_some() {
        "AND q.outcome IS NOT NULL FOR UPDATE OF r"
    } else {
        ""
    };
    let row = tx
        .query_opt(
            &format!(
                "SELECT r.command,r.state,r.outcome,q.outcome,a.inputs,
                        workflow_ts_seconds(clock_timestamp())
                 FROM workflow_task_runs r
                 LEFT JOIN workflow_task_quality q ON q.attempt_id=r.attempt_id
                 JOIN workflow_task_attempts a ON a.id=r.attempt_id
                 WHERE r.workspace_id=$1 AND r.project_id=$2 AND r.conversation_id=$3
                   AND r.task_id=$4 AND r.attempt_id=$5 {lock_reviewed_run}"
            ),
            &[&s.workspace, &s.project, &s.conversation, &task, &attempt],
        )
        .await?
        .ok_or(StoreError::NotFound)?;
    if tx
        .query_opt(
            "SELECT 1 FROM workflow_task_recovery_confirmations WHERE parent_attempt_id=$1",
            &[&attempt],
        )
        .await?
        .is_some()
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let mut result = preview(&row, s, task, attempt, expected_digests)?;
    let catalog = crate::store::repositories::task_repository(
        tx,
        s.workspace,
        s.project,
        &result.command.repository,
        expected_digests.is_some(),
    )
    .await?;
    let receipt = crate::store::engineering::require_accepted(tx, s, task, attempt).await?;
    let marker = format!("<!-- ayni-publication:{attempt} -->");
    let original = result
        .command
        .body
        .strip_suffix(&marker)
        .ok_or(StoreError::CorruptState)?;
    result.command.body = format!("{original}Independent acceptance: `{receipt}`\n\n{marker}");
    if result.command.body.len() > 24 * 1024 {
        return Err(StoreError::InvalidInput("publication_metadata"));
    }
    // Independent acceptance above and a matching signed target are both
    // mandatory for catalog-backed delivery.
    if let Some(id) = catalog {
        let command = &mut result.command;
        let binding = publisher(s.workspace, &command.repository, &id)
            .filter(|target| target.matches(s.workspace, &command.repository, &id))
            .ok_or(StoreError::TaskExecutionConflict)?;
        command.author_name.clone_from(&binding.bot_login);
        command.author_email = binding.email();
        command.commit_message = command.signed_message();
        command.app = Some(binding);
    }
    Ok(result)
}

fn preview(
    row: &Row,
    s: PlanScope<'_>,
    task: &str,
    attempt: &str,
    expected_digests: Option<(&str, &str)>,
) -> Result<PublicationPreview, StoreError> {
    let coding: TaskCommand = decode(&row.get::<_, Vec<u8>>(0))?;
    let outcome: TaskOutcome = decode(
        &row.get::<_, Option<Vec<u8>>>(2)
            .ok_or(StoreError::TaskExecutionConflict)?,
    )?;
    let quality_bytes = row
        .get::<_, Option<Vec<u8>>>(3)
        .ok_or(StoreError::TaskExecutionConflict)?;
    let quality: QualityOutcome = decode(&quality_bytes)?;
    let patch_digest = digest(outcome.patch.as_bytes());
    let quality_digest = digest(&quality_bytes);
    if row.get::<_, String>(1) != "completed"
        || outcome.state != "completed"
        || outcome.patch.is_empty()
        || !outcome.validate()
        || quality.state != "passed"
        || !quality.validate()
        || quality.snapshot_digest != snapshot_digest(&coding, &outcome)
        || expected_digests
            .is_some_and(|(patch, quality)| patch != patch_digest || quality != quality_digest)
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let inputs: ExecutionInputs = decode(&row.get::<_, Vec<u8>>(4))?;
    let repository = github_repository(&inputs.repository)
        .ok_or(StoreError::InvalidInput("publication_repository"))?;
    let base_branch =
        base_branch(&inputs.source_ref).ok_or(StoreError::InvalidInput("publication_base"))?;
    let publication_id = attempt.to_owned();
    let title = ayni_orchestrator_events::task_publication::title(&coding.objective);
    let author_name = "Ayni Orchestrator".to_owned();
    let author_email = "orchestrator@ayni.build".to_owned();
    let commit_message =
        format!("{title}\n\nSigned-off-by: {author_name} <{author_email}>\nai-generated: true\n");
    let body = ayni_orchestrator_events::task_publication::body(
        &coding,
        &quality,
        &quality_digest,
        &patch_digest,
        &publication_id,
    );
    if body.len() > 24 * 1024 {
        return Err(StoreError::InvalidInput("publication_metadata"));
    }
    let command = PublicationCommand {
        app: None,
        publication_id,
        attempt_id: attempt.into(),
        task_id: task.into(),
        workspace_id: s.workspace.into(),
        project_id: s.project.into(),
        conversation_id: s.conversation.into(),
        generation: 1,
        repository,
        base_branch: coding
            .revision_target
            .as_ref()
            .map_or(base_branch, |r| r.base_branch.clone()),
        branch: format!(
            "task/{}",
            coding
                .revision_target
                .as_ref()
                .map_or(attempt, |r| r.publication_id.as_str())
        ),
        revision_target: coding.revision_target,
        source_commit: coding.source_commit,
        source_pack_digest: coding.source_pack_digest,
        lock_digest: coding.lock_digest,
        patch: outcome.patch,
        quality_digest,
        patch_digest,
        title,
        body,
        author_name,
        author_email,
        commit_message,
        commit_timestamp: row.get(5),
        deadline_seconds: row.get::<_, i64>(5) + 600,
    };
    Ok(PublicationPreview {
        command,
        source_ref: inputs.source_ref,
    })
}
