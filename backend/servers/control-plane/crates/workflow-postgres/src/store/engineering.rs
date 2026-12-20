//! Verification evidence is bound to the exact approved content and sealed candidate.
use super::{StoreError, WorkflowStore, support, task_runs};
use crate::plans::{PlanScope, PlanTaskSpecification};
use ayni_orchestrator_events::{
    task_execution::{EngineeringGrant, ProbeResult, TaskRun, digest},
    task_quality::snapshot_digest,
};
use serde::Serialize;
use tokio_postgres::Transaction;

mod repair;
mod steps;
pub(super) use repair::repair_after_cleanup;
pub use steps::Step;

#[derive(Debug, Clone, Serialize)]
pub struct Judgment {
    pub id: String,
    pub approved: bool,
    pub reason: String,
}

pub struct Decision<'a> {
    pub digest: &'a str,
    pub id: &'a str,
    pub approved: bool,
    pub reason: &'a str,
    pub key: &'a str,
}

#[derive(Debug)]
pub struct Evidence {
    pub candidate: String,
    pub quality: String,
    pub checks: Vec<ProbeResult>,
    pub decisions: Vec<Judgment>,
    pub pending: Vec<String>,
    pub accepted: bool,
    pub acceptance: String,
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, StoreError> {
    serde_json::to_vec(value).map_err(|_| StoreError::CorruptState)
}

fn valid_results(grant: &EngineeringGrant, results: &[ProbeResult]) -> bool {
    let ids = grant
        .commands
        .iter()
        .chain(grant.checks.iter().map(|p| &p.id));
    if results.len() != grant.commands.len() + grant.checks.len() {
        return false;
    }
    ids.zip(results).all(|(id, r)| {
        if &r.id != id || !matches!(r.state.as_str(), "passed" | "failed" | "blocked") {
            return false;
        }
        if r.state == "blocked" {
            return r.exit_code.is_none();
        }
        let probe = grant.checks.iter().find(|p| p.id == r.id);
        r.stdout_digest
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && r == &ProbeResult::evaluate(id, r.exit_code, &r.stdout_digest, probe)
    })
}

fn identity(run: &TaskRun) -> Result<(String, String), StoreError> {
    let out = run
        .outcome
        .as_ref()
        .ok_or(StoreError::TaskExecutionConflict)?;
    let q = run
        .quality
        .as_ref()
        .ok_or(StoreError::TaskExecutionConflict)?;
    let c = &run.command;
    if q.snapshot_digest != snapshot_digest(c, out)
        || c.lock_digest != q.lock_digest
        || c.runtime_image != q.runtime_image
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let quality = digest(&encode(q)?);
    let id = digest(&encode(&(
        &c.attempt_id,
        &c.version_id,
        &c.content_digest,
        &c.source_commit,
        &c.runtime_image,
        &c.lock_digest,
        &q.snapshot_digest,
        &quality,
        &c.engineering,
    ))?);
    Ok((id, quality))
}

pub(crate) async fn report(
    tx: &Transaction<'_>,
    attempt: &str,
    results: &[ProbeResult],
) -> Result<(), StoreError> {
    let row=tx.query_one("SELECT workspace_id,project_id,conversation_id,task_id FROM workflow_task_runs WHERE attempt_id=$1",&[&attempt]).await?;
    let scope = PlanScope {
        workspace: row.get(0),
        project: row.get(1),
        conversation: row.get(2),
    };
    let task: &str = row.get(3);
    let run = task_runs::read(tx, scope, task, attempt).await?;
    let grant = run
        .command
        .engineering
        .as_ref()
        .ok_or(StoreError::TaskExecutionConflict)?;
    if !valid_results(grant, results) {
        return Err(StoreError::InvalidInput("probe_results"));
    }
    let (candidate, _) = identity(&run)?;
    let bytes = encode(&results)?;
    let count=tx.execute("INSERT INTO workflow_candidate_reports(attempt_id,candidate_digest,report) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",&[&attempt,&candidate,&bytes]).await?;
    if count == 0 {
        tx.query_opt("SELECT 1 FROM workflow_candidate_reports WHERE attempt_id=$1 AND candidate_digest=$2 AND report=$3",&[&attempt,&candidate,&bytes]).await?.ok_or(StoreError::TaskExecutionConflict)?;
    }
    Ok(())
}

pub(super) async fn evidence(tx: &Transaction<'_>, run: &TaskRun) -> Result<Evidence, StoreError> {
    let c = &run.command;
    let attempt = &c.attempt_id;
    let grant = c
        .engineering
        .as_ref()
        .ok_or(StoreError::InvalidInput("independent_checks_required"))?;
    let (candidate, quality) = identity(run)?;
    let spec: PlanTaskSpecification = serde_json::from_slice(
        tx.query_one(
            "SELECT specification FROM workflow_tasks WHERE id=$1",
            &[&c.task_id],
        )
        .await?
        .get(0),
    )
    .map_err(|_| StoreError::CorruptState)?;
    if spec.engineering.as_ref() != Some(grant) {
        return Err(StoreError::CorruptState);
    }
    let report=tx.query_opt("SELECT report FROM workflow_candidate_reports WHERE attempt_id=$1 AND candidate_digest=$2",&[attempt,&candidate]).await?;
    let checks: Vec<ProbeResult> = report
        .map(|r| serde_json::from_slice(r.get(0)))
        .transpose()
        .map_err(|_| StoreError::CorruptState)?
        .unwrap_or_default();
    let decisions=tx.query("SELECT criterion,approved,reason FROM workflow_candidate_decisions WHERE attempt_id=$1 ORDER BY criterion",&[attempt]).await?.iter()
        .map(|r|Judgment{id:r.get(0),approved:r.get(1),reason:r.get(2)}).collect::<Vec<_>>();
    let mut pending = spec.judgment_ids;
    pending.retain(|id| !decisions.iter().any(|d| d.id == *id));
    let accepted = run.state == "completed"
        && run
            .outcome
            .as_ref()
            .is_some_and(|o| o.state == "completed" && !o.patch.is_empty())
        && run
            .quality
            .as_ref()
            .is_some_and(|q| q.state == "passed" && q.validate())
        && valid_results(grant, &checks)
        && checks.iter().all(|r| r.state == "passed")
        && pending.is_empty()
        && decisions.iter().all(|d| d.approved);
    let acceptance = if accepted {
        digest(&encode(&(&candidate, &checks, &decisions))?)
    } else {
        String::new()
    };
    Ok(Evidence {
        candidate,
        quality,
        checks,
        decisions,
        pending,
        accepted,
        acceptance,
    })
}

pub(super) async fn require_accepted(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    task: &str,
    attempt: &str,
) -> Result<String, StoreError> {
    let run = task_runs::read(tx, scope, task, attempt).await?;
    let ev = evidence(tx, &run).await?;
    if !ev.accepted {
        return Err(StoreError::TaskExecutionConflict);
    }
    Ok(ev.acceptance)
}

impl WorkflowStore {
    /// Read authoritative evidence for one frozen candidate.
    /// # Errors
    /// Rejects missing or incorrectly scoped task identities and incomplete execution.
    pub async fn candidate_evidence(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
    ) -> Result<Evidence, StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .read_only(true)
            .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
            .start()
            .await?;
        let run = task_runs::read(&tx, scope, task, attempt).await?;
        let result = evidence(&tx, &run).await?;
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }

    /// Retain the operator's judgment on one pre-designated non-executable criterion.
    /// # Errors
    /// Rejects stale candidate, conflicting decisions, missing checks and unauthorized criteria.
    pub async fn decide_candidate(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        d: Decision<'_>,
    ) -> Result<(), StoreError> {
        support::validate_key(d.key)?;
        if d.reason.trim().is_empty() || d.reason.len() > 2048 || d.reason.contains('\0') {
            return Err(StoreError::InvalidInput("decision_reason"));
        }
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        task_runs::lock(&tx).await?;
        let run = task_runs::read(&tx, scope, task, attempt).await?;
        let ev = evidence(&tx, &run).await?;
        if ev.candidate != d.digest {
            return Err(StoreError::TaskExecutionConflict);
        }
        if let Some(row)=tx.query_opt("SELECT criterion,approved,reason FROM workflow_candidate_decisions WHERE attempt_id=$1 AND idempotency_key=$2",&[&attempt,&d.key]).await?{
            if (row.get::<_,&str>(0),row.get::<_,bool>(1),row.get::<_,&str>(2))!=(d.id,d.approved,d.reason){
                return Err(StoreError::TaskExecutionConflict);
            }
        }else{
            if !ready_for_judgment(&run,&ev,d.id) || tx.query_opt("SELECT 1 FROM workflow_task_recovery_confirmations WHERE parent_attempt_id=$1",&[&attempt]).await?.is_some(){
                return Err(StoreError::TaskExecutionConflict);
            }
            tx.execute("INSERT INTO workflow_candidate_decisions(attempt_id,criterion,idempotency_key,approved,reason) VALUES($1,$2,$3,$4,$5)",&[&attempt,&d.id,&d.key,&d.approved,&d.reason]).await?;
            task_runs::update(&tx,scope,task,attempt,"task_candidate_decision").await?;
        }
        tx.commit().await?;
        driver.abort();
        Ok(())
    }
}

fn ready_for_judgment(run: &TaskRun, ev: &Evidence, id: &str) -> bool {
    run.state == "completed"
        && ev.pending.iter().any(|pending| pending == id)
        && run
            .outcome
            .as_ref()
            .is_some_and(|o| o.state == "completed" && !o.patch.is_empty())
        && run
            .quality
            .as_ref()
            .is_some_and(|q| q.state == "passed" && q.validate())
        && run
            .command
            .engineering
            .as_ref()
            .is_some_and(|g| valid_results(g, &ev.checks))
        && ev.checks.iter().all(|r| r.state == "passed")
}
