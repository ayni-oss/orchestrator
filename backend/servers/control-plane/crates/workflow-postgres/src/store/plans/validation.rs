use super::{StoreError, WorkflowStore, approval, reads, support, validate_scope};
use crate::{
    plans::{PlanApprovalBlocker, PlanScope, PlanValidation},
    store::repositories::plan_repository_readiness,
};
use std::collections::BTreeMap;
use tokio_postgres::IsolationLevel;

impl WorkflowStore {
    /// Check the exact current draft or approved head with its local prerequisites.
    /// The read cannot prepare a runtime, admit tasks or advance a conversation.
    ///
    /// # Errors
    /// Rejects invalid identities, stale heads, digest mismatches and unavailable state.
    pub async fn validate_plan_version(
        &self,
        scope: PlanScope<'_>,
        plan: &str,
        expected: &str,
        digest: &str,
    ) -> Result<PlanValidation, StoreError> {
        validate_scope(scope)?;
        support::validate_id(plan, "plan_id")?;
        support::validate_id(expected, "expected_version_id")?;
        approval::validate_digest(digest)?;
        let (mut client, driver) = crate::connect(&self.database_url).await?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let version = reads::version(&tx, scope, plan, "").await?;
        approval::require_reviewed_head(&version, expected, digest)?;
        let mut approval_blockers = version.content.scope_blockers();
        if reads::has_approval(&tx, plan).await? {
            approval_blockers.push(PlanApprovalBlocker::AlreadyApproved);
        }
        let mut repositories = BTreeMap::new();
        let mut tasks = Vec::with_capacity(version.content.tasks.len());
        for task in &version.content.tasks {
            let readiness = if let Some(url) = task.catalog_url() {
                if let std::collections::btree_map::Entry::Vacant(entry) = repositories.entry(url) {
                    entry.insert(
                        plan_repository_readiness(&tx, scope.workspace, scope.project, url).await?,
                    );
                }
                repositories.get(url).and_then(Option::as_ref)
            } else {
                None
            };
            tasks.push(task.validation(readiness));
        }
        tx.commit().await?;
        driver.abort();
        Ok(PlanValidation {
            plan_id: version.plan_id,
            version_id: version.id,
            content_digest: version.content_digest,
            approval_blockers,
            tasks,
        })
    }
}
