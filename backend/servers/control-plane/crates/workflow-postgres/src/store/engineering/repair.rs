//! A failed verifier result may authorize the next bounded round only after pod cleanup.
use super::{StoreError, TaskRun, Transaction, encode, evidence, support};
use crate::{
    plans::PlanScope,
    store::{
        runtime_preparations,
        task_recovery::{self, ConfirmRecovery, ProposalInput, RecoveryContent, RecoveryProposal},
    },
};
use ayni_orchestrator_events::task_execution::{TaskCommand, TaskRecoveryCommand, digest};

fn remaining_tokens(run: &TaskRun) -> Option<u32> {
    if run.provider_state != "settled" {
        return None;
    }
    let used = match run.outcome.as_ref()?.total_tokens {
        Some(used) => u32::try_from(used).ok()?,
        None if run.command.provider == "scripted" => 0,
        None => return None,
    };
    run.command.max_tokens.checked_sub(used).filter(|n| *n > 0)
}

async fn still_authorized(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    c: &TaskCommand,
) -> Result<bool, StoreError> {
    match runtime_preparations::task_runtime(
        tx,
        scope,
        &c.repository,
        &c.runtime_image,
        &c.lock_digest,
    )
    .await
    {
        Ok(Some(runtime)) if runtime.preparation_id == c.runtime_preparation_id => {}
        Ok(None) if c.runtime_preparation_id.is_empty() && c.provider == "scripted" => {}
        Ok(_)
        | Err(
            StoreError::TaskExecutionConflict | StoreError::NotFound | StoreError::InvalidInput(_),
        ) => return Ok(false),
        Err(e) => return Err(e),
    }
    if c.provider == "scripted" {
        return Ok(true);
    }
    Ok(tx.query_opt("SELECT 1 FROM workflow_agent_configurations a JOIN workflow_connections p ON a.connection_id=p.id WHERE a.workspace_id=$1 AND a.revision_id=$2 AND p.enabled AND p.status='ready' AND p.active_credential_revision=$3 AND p.capability='llm' FOR SHARE OF p",
        &[&c.workspace_id,&c.configuration_revision_id,&c.provider_credential_revision]).await?.is_some())
}

pub(in crate::store) async fn repair_after_cleanup(
    tx: &Transaction<'_>,
    run: &TaskRun,
) -> Result<(), StoreError> {
    let c = &run.command;
    let Some(grant) = c.engineering.as_ref() else {
        return Ok(());
    };
    let Some(q) = &run.quality else {
        return Ok(());
    };
    let ev = evidence(tx, run).await?;
    if ev.accepted || !matches!(q.state.as_str(), "passed" | "failed") {
        return Ok(());
    }
    let failures = ev
        .checks
        .iter()
        .filter(|r| r.state == "failed")
        .map(|r| format!("{} exit {:?}", r.id, r.exit_code))
        .collect::<Vec<_>>();
    if q.state == "passed" && failures.is_empty() {
        return Ok(());
    }
    if !failures.is_empty() {
        tx.execute("INSERT INTO workflow_task_feedback(id,workspace_id,project_id,conversation_id,task_id,attempt_id,category,safe_reason) VALUES($1,$2,$3,$4,$5,$6,'quality','behavior_failed') ON CONFLICT(attempt_id,category) DO NOTHING",
            &[&support::new_id(),&c.workspace_id,&c.project_id,&c.conversation_id,&c.task_id,&c.attempt_id]).await?;
    }
    let Some(tokens) = remaining_tokens(run) else {
        return Ok(());
    };
    let scope = PlanScope {
        workspace: &c.workspace_id,
        project: &c.project_id,
        conversation: &c.conversation_id,
    };
    let row = tx
        .query_one(
            "SELECT floor(extract(epoch FROM deadline_at-clock_timestamp()))::bigint,
        (SELECT count(*) FROM workflow_task_runs WHERE task_id=$2),
        (SELECT count(*) FROM workflow_task_runs WHERE state='queued')
        FROM workflow_task_runs WHERE attempt_id=$1",
            &[&c.attempt_id, &c.task_id],
        )
        .await?;
    let Some(seconds) = row
        .get::<_, Option<i64>>(0)
        .and_then(|s| u32::try_from(s).ok())
        .filter(|s| *s > 0)
    else {
        return Ok(());
    };
    if row.get::<_, i64>(1) >= i64::from(grant.max_rounds)
        || row.get::<_, i64>(2) >= 32
        || !still_authorized(tx, scope, c).await?
    {
        return Ok(());
    }
    let reason = format!(
        "Repair the saved changes. Managed quality {}. Failed checks [{}].",
        q.state,
        failures.join(", ")
    );
    let request = ProposalInput {
        feedback_id: tx
            .query_one(
                "SELECT id FROM workflow_task_feedback WHERE attempt_id=$1 AND category='quality'",
                &[&c.attempt_id],
            )
            .await?
            .get(0),
        action: "continue".into(),
        explanation: reason,
        additional_seconds: seconds.min(c.max_seconds),
        additional_tokens: tokens,
    };
    queue(tx, scope, run, request).await
}

async fn queue(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    run: &TaskRun,
    request: ProposalInput,
) -> Result<(), StoreError> {
    let c = &run.command;
    let source: Vec<u8> = tx
        .query_one(
            "SELECT source_pack FROM workflow_task_runs WHERE attempt_id=$1",
            &[&c.attempt_id],
        )
        .await?
        .get(0);
    if source.is_empty() || digest(&source) != c.source_pack_digest {
        return Ok(());
    }
    let evidence = task_recovery::frozen_evidence(tx, scope, &c.task_id, &c.attempt_id).await?;
    if evidence.provider_uncertain || !evidence.patch_available {
        return Ok(());
    }
    let reason = if evidence.quality_state == "failed" {
        "quality_failed"
    } else {
        "behavior_failed"
    };
    let proposal = RecoveryContent::Proposal(Box::new(RecoveryProposal {
        request: request.clone(),
        safe_reason: reason.into(),
        evidence,
    }));
    let bytes = encode(&proposal)?;
    let id = support::new_id();
    let hash = digest(&bytes);
    let mut child = c.clone();
    child.attempt_id = support::new_id();
    child.generation = 1;
    child.max_tokens = request.additional_tokens;
    child.max_seconds = request.additional_seconds;
    let patch = run
        .outcome
        .as_ref()
        .ok_or(StoreError::CorruptState)?
        .patch
        .clone();
    child.recovery = Some(TaskRecoveryCommand {
        parent_attempt_id: c.attempt_id.clone(),
        proposal_id: id.clone(),
        proposal_digest: hash.clone(),
        action: request.action,
        explanation: request.explanation,
        seed_patch_digest: digest(patch.as_bytes()),
        seed_patch: patch,
        quality_reason: reason.into(),
        ..Default::default()
    });
    let key = "worker:approved-repair";
    tx.execute("INSERT INTO workflow_task_recovery(id,workspace_id,project_id,conversation_id,task_id,attempt_id,idempotency_key,request_digest,kind,content) VALUES($1,$2,$3,$4,$5,$6,$7,$8,'proposal',$9)",
        &[&id,&scope.workspace,&scope.project,&scope.conversation,&c.task_id,&c.attempt_id,&key,&hash.as_bytes(),&bytes]).await?;
    let confirm = ConfirmRecovery {
        proposal_id: &id,
        proposal_digest: &hash,
        key,
        acknowledge_uncertainty: false,
    };
    let receipt = task_recovery::confirmation::admit(tx, scope, &child, &source, &confirm).await?;
    let binding = support::request_digest(
        "ApprovedEngineeringRepair",
        &[c.content_digest.as_bytes(), hash.as_bytes()],
    );
    tx.execute("INSERT INTO workflow_task_recovery_confirmations(proposal_id,parent_attempt_id,attempt_id,request_digest,result) VALUES($1,$2,$3,$4,$5)",
        &[&id,&c.attempt_id,&child.attempt_id,&&binding[..],&encode(&receipt)?]).await?;
    Ok(())
}
