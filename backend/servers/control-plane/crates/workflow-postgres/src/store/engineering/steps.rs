//! Step sequence belongs to an immutable attempt. A repair has its own cursor.
use super::{StoreError, WorkflowStore, task_runs};
use crate::plans::PlanScope;
use ayni_orchestrator_events::task_execution::{ProbeResult, TaskRun, digest};

pub struct Step {
    pub sequence: u32,
    pub kind: String,
    pub name: String,
    pub state: String,
    pub digest: String,
    pub total_tokens: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub available_tokens: Option<u32>,
    pub available_seconds: Option<u32>,
    pub parent_attempt_id: String,
}

fn history(run: &TaskRun, checks: Vec<ProbeResult>) -> Vec<Step> {
    let mut list = Vec::new();
    let mut add = |kind: &str, name: &str, state: &str, hash: &str, total_tokens| {
        let sequence = u32::try_from(list.len() + 1).unwrap_or(u32::MAX);
        list.push(Step {
            sequence,
            kind: kind.into(),
            name: name.into(),
            state: state.into(),
            digest: hash.into(),
            total_tokens,
            input_tokens: None,
            output_tokens: None,
            available_tokens: None,
            available_seconds: None,
            parent_attempt_id: String::new(),
        });
    };
    let c = &run.command;
    add(
        "grant",
        "approved-plan",
        "reserved",
        &c.content_digest,
        None,
    );
    if let Some(o) = &run.outcome {
        add(
            "model",
            &c.provider,
            &run.provider_state,
            &o.request_digest,
            o.total_tokens,
        );
        if !o.patch.is_empty() {
            if c.engineering.is_some() {
                add(
                    "tool",
                    "submit_candidate",
                    &o.state,
                    &digest(o.patch.as_bytes()),
                    None,
                );
            }
            add(
                "checkpoint",
                "patch",
                &o.state,
                &digest(o.patch.as_bytes()),
                None,
            );
        }
    }
    if let Some(q) = &run.quality {
        add("quality", "ayni", &q.state, &q.snapshot_digest, None);
        for check in checks {
            let command = c
                .engineering
                .as_ref()
                .is_some_and(|g| g.commands.contains(&check.id));
            add(
                if command { "command" } else { "check" },
                &check.id,
                &check.state,
                &check.stdout_digest,
                None,
            );
        }
    }
    if matches!(
        run.state.as_str(),
        "completed" | "failed" | "cancelled" | "interrupted"
    ) {
        add("cleanup", "worker", &run.state, "", None);
    }
    for step in &mut list {
        if step.kind == "grant" {
            step.available_tokens = Some(c.max_tokens);
            step.available_seconds = Some(c.max_seconds);
            if let Some(recovery) = &c.recovery {
                step.parent_attempt_id
                    .clone_from(&recovery.parent_attempt_id);
            }
        } else if step.kind == "model"
            && let Some(o) = &run.outcome
        {
            step.input_tokens = o.input_tokens;
            step.output_tokens = o.output_tokens;
            if run.provider_state == "settled" {
                step.available_tokens = o
                    .total_tokens
                    .and_then(|n| u32::try_from(n).ok())
                    .and_then(|n| c.max_tokens.checked_sub(n));
            }
        }
    }
    list
}

impl WorkflowStore {
    /// Page through the retained execution records without returning model or process output.
    /// # Errors
    /// Rejects invalid scope, page size, corrupt records or an unknown attempt.
    pub async fn task_steps(
        &self,
        scope: PlanScope<'_>,
        task: &str,
        attempt: &str,
        after: u32,
        limit: u32,
    ) -> Result<(Vec<Step>, u32), StoreError> {
        task_runs::validate_attempt_scope(scope, task, attempt)?;
        if limit > 64 {
            return Err(StoreError::InvalidInput("limit"));
        }
        let size = if limit == 0 { 20 } else { limit as usize };
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .read_only(true)
            .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
            .start()
            .await?;
        let run = task_runs::read(&tx, scope, task, attempt).await?;
        let report = tx
            .query_opt(
                "SELECT report FROM workflow_candidate_reports WHERE attempt_id=$1",
                &[&attempt],
            )
            .await?;
        let checks = report
            .map(|r| serde_json::from_slice(r.get(0)))
            .transpose()
            .map_err(|_| StoreError::CorruptState)?
            .unwrap_or_default();
        let mut steps = history(&run, checks)
            .into_iter()
            .filter(|s| s.sequence > after);
        let page: Vec<_> = steps.by_ref().take(size).collect();
        let next = if steps.next().is_some() {
            page.last().map_or(0, |s| s.sequence)
        } else {
            0
        };
        tx.commit().await?;
        driver.abort();
        Ok((page, next))
    }
}
