//! Repository planning authority is scoped to one admitted conversation turn.
//! A branch is resolved once, outside transactions. No GitHub token is retained.
use super::{
    StoreError, WorkflowStore, publications,
    repositories::{self, Repository},
    support,
};
use crate::{model::CommandReceipt, plans::PlanScope};
use ayni_orchestrator_events::{
    plan_proposals::PlanContent,
    research::{Citation, Query},
    task_execution::digest,
    task_publication::{base_branch, oid},
    v1::{ConversationTurnBinding, ProviderCallEvidence, RepositorySnapshot},
};
use prost::Message as _;
use tokio_postgres::Transaction;

pub(super) fn message_digest(
    workspace: &str,
    project: &str,
    conversation: &str,
    content: &str,
    research: Option<&Selected<'_>>,
) -> [u8; 32] {
    research.map_or_else(
        || {
            support::request_digest(
                "SendMessage",
                &[
                    workspace.as_bytes(),
                    project.as_bytes(),
                    conversation.as_bytes(),
                    content.as_bytes(),
                ],
            )
        },
        |selected| selected.request.digest(),
    )
}

#[derive(Clone, Copy)]
pub struct Request<'a> {
    pub scope: PlanScope<'a>,
    pub key: &'a str,
    pub content: &'a str,
    pub repository_id: &'a str,
    pub branch: &'a str,
    pub publication_id: &'a str,
}

impl Request<'_> {
    pub(super) fn digest(&self) -> [u8; 32] {
        support::request_digest(
            "SendMessage",
            &[
                self.scope.workspace.as_bytes(),
                self.scope.project.as_bytes(),
                self.scope.conversation.as_bytes(),
                self.content.as_bytes(),
                self.repository_id.as_bytes(),
                self.branch.as_bytes(),
                self.publication_id.as_bytes(),
            ],
        )
    }

    async fn resolve(&self, tx: &Transaction<'_>) -> Result<Target, StoreError> {
        let s = self.scope;
        let (id, branch, follows) = if self.publication_id.is_empty() {
            support::validate_id(self.repository_id, "repository_id")?;
            if self.branch.starts_with("task/") || self.branch.starts_with("refs/") {
                return Err(StoreError::InvalidInput("branch"));
            }
            (
                self.repository_id.to_owned(),
                self.branch.to_owned(),
                String::new(),
            )
        } else {
            if !self.branch.is_empty() || !self.repository_id.is_empty() {
                return Err(StoreError::InvalidInput("publication_id"));
            }
            prior(tx, s, self.publication_id).await?
        };
        let (repo, revision) = access(tx, s.workspace, &id).await?;
        let source_ref = format!(
            "refs/heads/{}",
            if branch.is_empty() {
                &repo.default_branch
            } else {
                &branch
            }
        );
        if base_branch(&source_ref).is_none()
            || source_ref.starts_with("refs/heads/task/") == self.publication_id.is_empty()
        {
            return Err(StoreError::InvalidInput("branch"));
        }
        let snapshot = RepositorySnapshot {
            repository_id: id,
            repository: format!("https://github.com/{}.git", repo.full_name),
            source_ref,
            commit_sha: String::new(),
            connection_revision: revision,
            publication_id: self.publication_id.into(),
            follows_plan_id: follows,
        };
        Ok(Target { repo, snapshot })
    }
}

async fn prior(
    tx: &Transaction<'_>,
    s: PlanScope<'_>,
    id: &str,
) -> Result<(String, String, String), StoreError> {
    support::validate_id(id, "publication_id")?;
    let statement = format!(
        "{} WHERE publication_id=$1 AND workspace_id=$2 AND project_id=$3 AND conversation_id=$4",
        publications::SELECT
    );
    let row = tx
        .query_opt(
            &statement,
            &[&id, &s.workspace, &s.project, &s.conversation],
        )
        .await?
        .ok_or(StoreError::NotFound)?;
    let run = publications::row(&row)?;
    let source_ref = format!("refs/heads/{}", run.command.branch);
    let target = publications::revision_target(tx, s, &run.command.repository, &source_ref)
        .await?
        .ok_or(StoreError::TaskExecutionConflict)?;
    if run.state != "draft"
        || run.outcome.as_ref().is_none_or(|o| {
            o.pr_number != target.pr_number || !matches!(o.pr_state.as_str(), "open" | "draft")
        })
    {
        return Err(StoreError::TaskExecutionConflict);
    }
    let repo =
        repositories::task_repository(tx, s.workspace, s.project, &run.command.repository, false)
            .await?
            .ok_or(StoreError::NotFound)?;
    let plan = tx
        .query_one(
            "SELECT plan_id FROM workflow_tasks WHERE id=$1 AND conversation_id=$2",
            &[&run.command.task_id, &s.conversation],
        )
        .await?
        .get(0);
    Ok((repo, run.command.branch, plan))
}

async fn access(
    tx: &Transaction<'_>,
    workspace: &str,
    id: &str,
) -> Result<(Repository, u64), StoreError> {
    repositories::lock_workspace_repository(tx, workspace, id).await?;
    let row = tx
        .query_opt(
            "SELECT r.*, c.revision AS source_revision FROM workflow_repositories r
        JOIN workflow_workspace_repositories w ON w.repository_id=r.id AND w.workspace_id=$1
        JOIN workflow_connections c ON c.id=r.connection_id
        WHERE r.id=$2 AND c.enabled AND c.capability='source_control' AND c.provider='github'
        AND c.status='ready' AND c.active_credential_revision<>''",
            &[&workspace, &id],
        )
        .await?
        .ok_or(StoreError::NotFound)?;
    let repo = repositories::repository(&row)?;
    Ok((repo, support::unsigned(row.get("source_revision"))?))
}

pub struct Target {
    pub repo: Repository,
    pub snapshot: RepositorySnapshot,
}

pub enum Admission {
    Replay(CommandReceipt),
    Resolve(Box<Target>),
}

pub(super) struct Selected<'a> {
    pub request: Request<'a>,
    pub snapshot: &'a RepositorySnapshot,
}

impl Selected<'_> {
    pub(super) async fn retain(&self, tx: &Transaction<'_>, turn: &str) -> Result<(), StoreError> {
        let mut current = self.request.resolve(tx).await?.snapshot;
        current.commit_sha.clone_from(&self.snapshot.commit_sha);
        if !oid(&current.commit_sha) || &current != self.snapshot {
            return Err(StoreError::ConfigurationRevisionConflict);
        }
        tx.execute(
            "INSERT INTO workflow_research_snapshots(turn_id,snapshot) VALUES($1,$2)",
            &[&turn, &current.encode_to_vec()],
        )
        .await?;
        Ok(())
    }
}

pub(super) async fn snapshot(
    tx: &Transaction<'_>,
    turn: &str,
) -> Result<Option<RepositorySnapshot>, StoreError> {
    tx.query_opt(
        "SELECT snapshot FROM workflow_research_snapshots WHERE turn_id=$1",
        &[&turn],
    )
    .await?
    .map(|r| {
        RepositorySnapshot::decode(r.get::<_, Vec<u8>>(0).as_slice())
            .map_err(|_| StoreError::CorruptState)
    })
    .transpose()
}

/// Look up the originating proposal by plan, including operator-authored revisions.
/// Each new plan starts its own research boundary, even when it follows an earlier PR.
pub(super) async fn plan_snapshot(
    db: &(impl tokio_postgres::GenericClient + Sync),
    scope: PlanScope<'_>,
    plan: &str,
) -> Result<Option<RepositorySnapshot>, StoreError> {
    db.query_opt(
        "SELECT s.snapshot FROM workflow_plan_proposals p
         JOIN workflow_research_snapshots s ON s.turn_id=p.source_turn_id
         WHERE p.workspace_id=$1 AND p.project_id=$2 AND p.conversation_id=$3 AND p.plan_id=$4",
        &[&scope.workspace, &scope.project, &scope.conversation, &plan],
    )
    .await?
    .map(|row| {
        RepositorySnapshot::decode(row.get::<_, &[u8]>(0)).map_err(|_| StoreError::CorruptState)
    })
    .transpose()
}

impl WorkflowStore {
    /// Resolve the immutable source observed when the agent drafted this plan.
    /// # Errors
    /// Rejects invalid scope or corrupt retained source identity.
    pub async fn planning_source(
        &self,
        scope: PlanScope<'_>,
        plan: &str,
    ) -> Result<Option<RepositorySnapshot>, StoreError> {
        support::validate_scope(scope.workspace, scope.project, scope.conversation)?;
        support::validate_id(plan, "plan_id")?;
        let (client, driver) = crate::connect(&self.database_url).await?;
        let selected = plan_snapshot(&client, scope, plan).await?;
        driver.abort();
        Ok(selected)
    }

    /// Recover an admitted turn before looking up current source permissions.
    /// # Errors
    /// Rejects invalid scope, changed requests, missing repository grants and invalid follow-ups.
    pub async fn research_target(&self, request: Request<'_>) -> Result<Admission, StoreError> {
        let s = request.scope;
        support::validate_scope(s.workspace, s.project, s.conversation)?;
        support::validate_key(request.key)?;
        support::validate_text(request.content, 16_384, false, "content")?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        support::conversation(&tx, s.workspace, s.project, s.conversation).await?;
        let parent = format!("{}/{}/{}", s.workspace, s.project, s.conversation);
        let result = if let Some(((receipt, prior), _)) =
            support::find_receipt(&tx, "SendMessage", &parent, request.key).await?
        {
            support::ensure_digest(&prior, &request.digest())?;
            Admission::Replay(receipt)
        } else {
            Admission::Resolve(Box::new(request.resolve(&tx).await?))
        };
        tx.commit().await?;
        driver.abort();
        Ok(result)
    }

    /// Atomically bind an exact source selection and command receipt, including queued turns.
    /// # Errors
    /// A rotated connection or revoked repository blocks new admission.
    pub async fn send_researched(
        &self,
        request: Request<'_>,
        selected: &RepositorySnapshot,
        traceparent: Option<&str>,
    ) -> Result<CommandReceipt, StoreError> {
        let s = request.scope;
        support::validate_scope(s.workspace, s.project, s.conversation)?;
        support::validate_key(request.key)?;
        support::validate_text(request.content, 16_384, false, "content")?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        if let Some(parent) =
            traceparent.filter(|p| ayni_orchestrator_events::workflow::traceparent(p))
        {
            tx.query_one("SELECT set_config('ayni.traceparent',$1,true)", &[&parent])
                .await?;
        }
        let receipt = super::admit_message(
            &tx,
            request.key,
            s.workspace,
            s.project,
            s.conversation,
            request.content,
            Some(&Selected {
                request,
                snapshot: selected,
            }),
        )
        .await?;
        tx.commit().await?;
        driver.abort();
        Ok(receipt)
    }

    /// Recheck the selected workspace membership and immutable connection revision.
    /// # Errors
    /// Rejects absent, revoked, ambiguous or stale source identities.
    pub async fn research_repository(
        &self,
        binding: &ConversationTurnBinding,
        selected: &RepositorySnapshot,
    ) -> Result<Repository, StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let repo = current(&tx, binding, selected).await?;
        tx.commit().await?;
        driver.abort();
        Ok(repo)
    }

    /// Retain citations only after rechecking the live grant, command generation and cancellation.
    /// # Errors
    /// Rejects stale authority, reusing an invocation for different data or exceeding turn limits.
    pub async fn retain_research(
        &self,
        binding: &ConversationTurnBinding,
        selected: &RepositorySnapshot,
        query: &Query,
        output: &str,
        references: &[Citation],
    ) -> Result<(), StoreError> {
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client.transaction().await?;
        let turn = &binding.turn_id;
        tx.query_opt("SELECT t.id FROM workflow_turns t JOIN workflow_provider_calls p ON p.turn_id=t.id
          WHERE t.id=$1 AND t.workspace_id=$2 AND t.project_id=$3 AND t.conversation_id=$4 AND t.assignment_id=$5
            AND t.execution_state='processing' AND p.state='sending'
            AND NOT EXISTS (SELECT 1 FROM workflow_cancellation_receipts c WHERE c.turn_id=t.id AND c.cancellation_requested)
            FOR UPDATE OF t", &[&turn,&binding.workspace_id,&binding.project_id,&binding.conversation_id,&binding.assignment_id])
            .await?.ok_or(StoreError::NotFound)?;
        if !super::sessions::current_generation(&tx, turn).await?
            || snapshot(&tx, turn).await?.as_ref() != Some(selected)
        {
            return Err(StoreError::ConfigurationRevisionConflict);
        }
        current(&tx, binding, selected).await?;
        let input = digest(query.arguments.as_bytes());
        let result = digest(output.as_bytes());
        let citation = serde_json::to_vec(references).map_err(|_| StoreError::CorruptState)?;
        let replay = tx
            .query_opt(
                "SELECT tool,input_digest,output_digest,citation FROM workflow_research_reads
             WHERE turn_id=$1 AND invocation_id=$2",
                &[&turn, &query.invocation_id],
            )
            .await?;
        if let Some(row) = replay {
            if row.get::<_, &str>(0) != query.name
                || row.get::<_, &str>(1) != input
                || row.get::<_, &str>(2) != result
                || row.get::<_, &[u8]>(3) != citation
            {
                return Err(StoreError::IdempotencyConflict);
            }
        } else {
            let count: i64 = tx
                .query_one(
                    "SELECT count(*) FROM workflow_research_reads WHERE turn_id=$1",
                    &[&turn],
                )
                .await?
                .get(0);
            if count >= 8 {
                return Err(StoreError::Capacity("research_reads"));
            }
            tx.execute(
                "INSERT INTO workflow_research_reads
                 (turn_id,invocation_id,tool,input_digest,output_digest,citation)
                 VALUES($1,$2,$3,$4,$5,$6)",
                &[
                    &turn,
                    &query.invocation_id,
                    &query.name,
                    &input,
                    &result,
                    &citation,
                ],
            )
            .await?;
        }
        tx.commit().await?;
        driver.abort();
        Ok(())
    }
}

pub(super) async fn current(
    tx: &Transaction<'_>,
    binding: &ConversationTurnBinding,
    selected: &RepositorySnapshot,
) -> Result<Repository, StoreError> {
    let (repo, revision) = access(tx, &binding.workspace_id, &selected.repository_id).await?;
    if selected.connection_revision != revision
        || selected.repository != format!("https://github.com/{}.git", repo.full_name)
    {
        return Err(StoreError::ConfigurationRevisionConflict);
    }
    Ok(repo)
}

pub(super) fn citations(rows: Vec<Vec<u8>>) -> Result<Vec<Citation>, StoreError> {
    let mut list = Vec::new();
    for row in rows {
        list.extend(
            serde_json::from_slice::<Vec<Citation>>(&row).map_err(|_| StoreError::CorruptState)?,
        );
    }
    Ok(list)
}

pub(super) async fn proposal(
    tx: &Transaction<'_>,
    binding: &ConversationTurnBinding,
    content: &PlanContent,
    evidence: &ProviderCallEvidence,
) -> Result<Option<String>, StoreError> {
    let Some(source) = snapshot(tx, &binding.turn_id).await? else {
        // A provider cannot select expanded write permissions without
        // a caller-bound repository. Operator drafts have a separate path.
        return Ok(content
            .tasks
            .iter()
            .all(|task| task.engineering.is_none())
            .then(String::new));
    };
    if content
        .tasks
        .iter()
        .any(|task| task.repository != source.repository || task.source_ref != source.source_ref)
    {
        return Ok(None);
    }
    for call in &evidence.tool_invocations {
        if call.state != "completed" || call.name != ayni_orchestrator_events::research::READ {
            continue;
        }
        let retained = tx
            .query_opt(
                "SELECT 1 FROM workflow_research_reads WHERE turn_id=$1 AND invocation_id=$2
             AND tool=$3 AND input_digest=$4 AND output_digest=$5",
                &[
                    &binding.turn_id,
                    &call.invocation_id,
                    &call.name,
                    &call.input_digest,
                    &call.output_digest,
                ],
            )
            .await?;
        if retained.is_some() {
            return Ok(Some(source.follows_plan_id));
        }
    }
    Ok(None)
}
