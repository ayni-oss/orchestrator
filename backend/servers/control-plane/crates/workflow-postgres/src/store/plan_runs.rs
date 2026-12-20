//! Read-only views of current plan heads. An admission row is immutable. A
//! recovery confirmation selects a new leaf attempt without rewriting its parent.
use super::{StoreError, WorkflowStore, engineering, support, task_runs};
use crate::{
    execution::{ExecutionInputs, TaskExecutionPreparation},
    plans::{PlanScope, PlanTaskSpecification},
};
use ayni_orchestrator_events::{
    task_execution::{TaskOutcome, digest},
    task_publication::PublicationOutcome,
};
use tokio_postgres::{IsolationLevel, Row, Transaction};

pub struct PlanRun {
    pub workspace_id: String,
    pub project_id: String,
    pub conversation_id: String,
    pub plan_id: String,
    pub version_id: String,
    pub approval_id: String,
    pub revision: u64,
    pub cursor: String,
    pub title: String,
    pub tasks: Vec<TaskRunFacts>,
}

pub struct ProjectPage {
    pub runs: Vec<PlanRun>,
    pub next_page_token: String,
}

#[derive(Default)]
pub struct TaskRunFacts {
    pub id: String,
    pub key: String,
    pub dependencies: Vec<String>,
    pub allowance: Option<crate::plans::TaskExecutionAllowance>,
    pub preparation_key: String,
    pub deadline: Option<i64>,
    pub preparation: Option<TaskExecutionPreparation>,
    pub inputs: Option<ExecutionInputs>,
    pub attempt_id: String,
    pub parent_attempt_id: String,
    pub state: String,
    pub provider_uncertain: bool,
    pub has_feedback: bool,
    pub outcome: Option<TaskOutcome>,
    pub quality_state: String,
    pub quality_digest: String,
    pub acceptance: Option<engineering::Evidence>,
    pub publication_id: String,
    pub publication_state: String,
    pub publication: Option<PublicationOutcome>,
    pub can_recheck_publication: bool,
    pub commit_sha: String,
    pub unanswered_questions: u64,
    pub recovery_proposals: u64,
}

const HEADS: &str = "
    SELECT p.id, p.current_version_id, p.conversation_id, a.id AS approval_id,
           c.revision, v.title, a.task_ids,
           GREATEST(COALESCE(w.pruned_through_cursor, 0), COALESCE(
               (SELECT max(u.cursor) FROM workflow_updates u WHERE u.conversation_id=c.id), 0
           )) AS resume
    FROM workflow_plans p
    JOIN workflow_conversations c ON c.id=p.conversation_id
    JOIN workflow_plan_versions v ON v.id=p.current_version_id
    LEFT JOIN workflow_watch_watermarks w ON w.conversation_id=c.id
    LEFT JOIN workflow_plan_approvals a ON a.plan_id=p.id
    WHERE p.workspace_id=$1 AND p.project_id=$2";

// The page query excludes source packs, worker commands and quality artifacts.
// Only engineering attempts with retained quality require a separate evidence
// lookup, in this same repeatable-read transaction.
const TASKS: &str = "
    SELECT t.id, t.proposed_task_key, t.specification, prep.result, prep.idempotency_key, a.inputs,
           workflow_ts_seconds(r.deadline_at) AS deadline,
           a.id AS attempt_id, parent.parent_attempt_id, r.state, r.provider_state,
           r.outcome, convert_from(q.outcome,'UTF8')::json->>'state' AS quality_state,
           'sha256:' || encode(sha256(q.outcome),'hex') AS quality_digest,
           p.publication_id, p.state AS publication_state, p.outcome AS publication, p.commit_sha,
           CASE WHEN p.state='blocked' THEN
               (convert_from(p.command,'UTF8')::json->>'revision_target') IS NOT NULL
           ELSE false END AS revision_target,
           decisions.unanswered, decisions.proposals,
           EXISTS (SELECT 1 FROM workflow_task_feedback WHERE attempt_id=a.id) AS has_feedback
    FROM workflow_plan_approvals approved
    CROSS JOIN LATERAL unnest(approved.task_ids) WITH ORDINALITY AS item(task_id, position)
    JOIN workflow_tasks t ON t.id=item.task_id AND t.approval_id=approved.id
    LEFT JOIN workflow_task_attempts a ON a.task_id=t.id AND NOT EXISTS (
        SELECT 1 FROM workflow_task_recovery_confirmations child WHERE child.parent_attempt_id=a.id
    )
    LEFT JOIN LATERAL (
        SELECT result, idempotency_key FROM workflow_task_preparations
        WHERE task_id=t.id AND (a.id IS NULL OR command_id=a.preparation_command_id)
        ORDER BY (convert_from(result,'UTF8')::json->>'conversation_revision')::bigint DESC LIMIT 1
    ) prep ON true
    LEFT JOIN workflow_task_recovery_confirmations parent ON parent.attempt_id=a.id
    LEFT JOIN workflow_task_runs r ON r.attempt_id=a.id
    LEFT JOIN workflow_task_quality q ON q.attempt_id=a.id
    LEFT JOIN workflow_task_publications p ON p.attempt_id=a.id
    LEFT JOIN LATERAL (
        SELECT count(*) FILTER (WHERE d.kind='question' AND answer.id IS NULL) AS unanswered,
               count(*) FILTER (WHERE d.kind='proposal') AS proposals
        FROM workflow_task_recovery d
        LEFT JOIN workflow_task_recovery answer ON answer.question_id=d.id
        WHERE d.attempt_id=a.id
    ) decisions ON true
    WHERE approved.id=$1 ORDER BY item.position";

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, StoreError> {
    serde_json::from_slice(bytes).map_err(|_| StoreError::CorruptState)
}

async fn task(
    tx: &Transaction<'_>,
    scope: PlanScope<'_>,
    row: &Row,
) -> Result<TaskRunFacts, StoreError> {
    let optional = |name| row.get::<_, Option<String>>(name).unwrap_or_default();
    let spec: PlanTaskSpecification = decode(row.get("specification"))?;
    let id: String = row.get("id");
    let attempt_id = optional("attempt_id");
    let quality_digest = optional("quality_digest");
    let acceptance = if spec.engineering.is_some() && !quality_digest.is_empty() {
        let run = task_runs::read(tx, scope, &id, &attempt_id).await?;
        if run.command.engineering.is_some() && run.quality.is_some() {
            Some(engineering::evidence(tx, &run).await?)
        } else {
            None
        }
    } else {
        None
    };
    let publication = row
        .get::<_, Option<&[u8]>>("publication")
        .map(decode)
        .transpose()?;
    let publication_state = optional("publication_state");
    let commit_sha = optional("commit_sha");
    let can_recheck_publication = super::publications::can_recheck(
        &publication_state,
        row.get("revision_target"),
        &commit_sha,
        publication.as_ref(),
    );
    Ok(TaskRunFacts {
        id,
        key: row.get("proposed_task_key"),
        dependencies: spec.depends_on,
        allowance: spec.allowance,
        preparation_key: optional("idempotency_key"),
        deadline: row.get("deadline"),
        preparation: row
            .get::<_, Option<&[u8]>>("result")
            .map(decode)
            .transpose()?,
        inputs: row
            .get::<_, Option<&[u8]>>("inputs")
            .map(decode)
            .transpose()?,
        attempt_id,
        parent_attempt_id: optional("parent_attempt_id"),
        state: optional("state"),
        has_feedback: row.get("has_feedback"),
        provider_uncertain: optional("provider_state") == "uncertain",
        outcome: row
            .get::<_, Option<&[u8]>>("outcome")
            .map(decode)
            .transpose()?,
        quality_state: optional("quality_state"),
        quality_digest,
        acceptance,
        publication_id: optional("publication_id"),
        publication_state,
        publication,
        can_recheck_publication,
        commit_sha,
        unanswered_questions: support::unsigned(row.get("unanswered"))?,
        recovery_proposals: support::unsigned(row.get("proposals"))?,
    })
}

async fn plan(
    tx: &Transaction<'_>,
    workspace: &str,
    project: &str,
    row: &Row,
) -> Result<PlanRun, StoreError> {
    let conversation_id: String = row.get("conversation_id");
    let approval_id: Option<String> = row.get("approval_id");
    let tasks = if let Some(id) = &approval_id {
        let scope = PlanScope {
            workspace,
            project,
            conversation: &conversation_id,
        };
        let mut tasks = Vec::new();
        for row in tx.query(TASKS, &[id]).await? {
            tasks.push(task(tx, scope, &row).await?);
        }
        let expected: Vec<String> = row.get("task_ids");
        if tasks.iter().map(|t| &t.id).ne(&expected) {
            return Err(StoreError::CorruptState);
        }
        tasks
    } else {
        Vec::new()
    };
    Ok(PlanRun {
        workspace_id: workspace.to_owned(),
        project_id: project.to_owned(),
        cursor: support::cursor(&conversation_id, row.get("resume")),
        conversation_id,
        plan_id: row.get("id"),
        version_id: row.get("current_version_id"),
        approval_id: approval_id.unwrap_or_default(),
        revision: support::unsigned(row.get("revision"))?,
        title: row.get("title"),
        tasks,
    })
}

impl WorkflowStore {
    /// Read the current plan version and all its admitted task states atomically.
    /// # Errors
    /// Rejects invalid or foreign scope and unreadable retained facts.
    pub async fn get_plan_run(
        &self,
        scope: PlanScope<'_>,
        id: &str,
    ) -> Result<PlanRun, StoreError> {
        support::validate_scope(scope.workspace, scope.project, scope.conversation)?;
        support::validate_id(id, "plan_id")?;
        let (mut client, _driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .read_only(true)
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .await?;
        let row = tx
            .query_opt(
                &format!("{HEADS} AND p.conversation_id=$3 AND p.id=$4"),
                &[&scope.workspace, &scope.project, &scope.conversation, &id],
            )
            .await?
            .ok_or(StoreError::NotFound)?;
        let result = plan(&tx, scope.workspace, scope.project, &row).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// Bound a page to the exact project and its conversation revisions. Reject
    /// a stale continuation instead of mixing observations from two snapshots.
    /// # Errors
    /// Returns scope, token, snapshot expiry or retained-state errors.
    pub async fn project_execution_snapshot(
        &self,
        workspace: &str,
        project: &str,
        token: &str,
        limit: u32,
    ) -> Result<ProjectPage, StoreError> {
        support::validate_id(workspace, "workspace_id")?;
        support::validate_id(project, "project_id")?;
        if limit > 8 || token.len() > 128 {
            return Err(StoreError::InvalidInput("execution_page"));
        }
        let limit = if limit == 0 { 4 } else { limit };
        let (mut client, _driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .read_only(true)
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .await?;
        support::require_project(&tx, workspace, project).await?;
        // Each task transition, decision and publication advances its owning
        // conversation. No global sequence with out-of-order commits is used.
        let boundary: String = tx
            .query_one(
                "SELECT encode(sha256(convert_to(COALESCE(string_agg(id || ':' || revision::text, ',' ORDER BY id),''),'UTF8')),'hex')
             FROM workflow_conversations WHERE workspace_id=$1 AND project_id=$2",
                &[&workspace, &project],
            )
            .await?
            .get(0);
        let page_token = |after: &str| {
            let hash = support::request_digest(
                "GetProjectExecutionSnapshot",
                &[
                    workspace.as_bytes(),
                    project.as_bytes(),
                    boundary.as_bytes(),
                    after.as_bytes(),
                ],
            );
            format!("{after}/{}", digest(&hash))
        };
        let after = if token.is_empty() {
            ""
        } else {
            let (id, _) = token
                .split_once('/')
                .ok_or(StoreError::InvalidInput("page_token"))?;
            support::validate_id(id, "page_token")?;
            if token != page_token(id) {
                return Err(StoreError::HistorySnapshotExpired);
            }
            id
        };
        let rows = tx
            .query(
                &format!("{HEADS} AND p.id>$3 ORDER BY p.id LIMIT $4"),
                &[&workspace, &project, &after, &(i64::from(limit) + 1)],
            )
            .await?;
        let mut runs = Vec::new();
        for row in rows.iter().take(limit as usize) {
            runs.push(plan(&tx, workspace, project, row).await?);
        }
        let next_page_token = runs
            .last()
            .filter(|_| rows.len() > runs.len())
            .map_or_else(String::new, |run| page_token(&run.plan_id));
        tx.commit().await?;
        Ok(ProjectPage {
            runs,
            next_page_token,
        })
    }
}
