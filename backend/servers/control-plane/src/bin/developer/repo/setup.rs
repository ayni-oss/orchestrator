//! Common source, approval and receipt checks for narrow pre-runtime draft PRs.
use super::super::validation::valid_bot;
use super::{Cli, Error, Result, Value, inspect, json, v1};
use ayni_orchestrator_events::task_publication::{base_branch, oid};
use v1::{OpenRepositoryUpgradeResponse as Receipt, ReviewRepositoryUpgradeRequest as Review};

pub(super) struct Snapshot {
    pub target: inspect::Source,
    pub request: Review,
    pub input: v1::RepositoryInspectionResult,
}

impl Snapshot {
    pub(super) async fn read(c: &Cli, selector: &str) -> Result<Self> {
        if selector.trim().is_empty() {
            return Err(Error::usage("Select an explicit repository."));
        }
        if c.state.workspace.is_empty() || c.state.project.is_empty() {
            return Err(Error::usage(
                "Select a workspace and project before reviewing a draft.",
            ));
        }
        let target = inspect::source(c, selector).await?;
        let inspection = inspect::latest(c, &target.repository.id)
            .await?
            .filter(|inspection| !inspection.id.is_empty())
            .ok_or_else(|| {
                Error::blocked("Run repo inspect for this branch before reviewing a draft.")
            })?;
        let input = inspect::completed(&target, &inspection)?.clone();
        let request = Review {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            repository_id: target.repository.id.clone(),
            inspection_id: inspection.id,
            expected_connection_revision: target.revision,
            base_branch: target.branch.clone(),
            expected_commit_sha: target.commit.clone(),
        };
        Ok(Self {
            target,
            request,
            input,
        })
    }

    pub(super) fn check(
        &self,
        source: Option<&Review>,
        repository: &str,
        provider_id: u64,
        branch: &str,
    ) -> Result<()> {
        if source != Some(&self.request)
            || repository != self.target.repository.full_name
            || provider_id != self.target.repository.provider_repository_id
            || provider_id == 0
        {
            return Err(Error::conflict(
                "Pull request review differs from the inspected source.",
            ));
        }
        if base_branch(&format!("refs/heads/{branch}")).is_none()
            || branch == self.request.base_branch
        {
            return Err(Error::invalid("Invalid draft pull request branch."));
        }
        Ok(())
    }
}

pub(super) fn authorize(
    c: &Cli,
    action: &str,
    value: &Value,
    allowed: bool,
    login: &str,
    user_id: u64,
) -> Result<Option<Value>> {
    if !allowed {
        let next = "Check the project's publication binding and the GitHub App's write permissions before approving this change.";
        if c.args.flag("approve") {
            return Err(Error::blocked(next));
        }
        return Ok(Some(json!({
            "action":action, "state":"publication_blocked", "approvalRequired":false,
            "review":value, "next":next,
        })));
    }
    if !valid_bot(login, &user_id.to_string()) {
        return Err(Error::invalid(
            "Missing or invalid GitHub App publication identity.",
        ));
    }
    if !c.approve(action, value)? {
        return c.preview(action, value).map(Some);
    }
    Ok(None)
}

pub(super) fn approved_source<'a>(c: &Cli, source: Option<&'a Review>) -> Result<&'a Review> {
    let source = source.ok_or_else(|| Error::invalid("Missing approved source."))?;
    if source.workspace_id != c.state.workspace || source.project_id != c.state.project {
        return Err(Error::conflict("Draft belongs to a different project."));
    }
    Ok(source)
}

pub(super) fn finish(
    c: &mut Cli,
    method: &str,
    key: &str,
    source: &Review,
    repository: &str,
    branch: &str,
    receipt: &Receipt,
) -> Result<Value> {
    check_receipt(repository, branch, receipt)?;
    if receipt.head_sha == source.expected_commit_sha {
        return Err(Error::conflict(
            "Pull request head has no change from the reviewed base.",
        ));
    }
    c.state.repository.clone_from(&source.repository_id);
    c.state.receipts.insert(key.into(), receipt.url.clone());
    c.state
        .receipts
        .insert(format!("{key}_head"), receipt.head_sha.clone());
    c.finish(method)?;
    Ok(json!({
        "repository":repository, "repository_id":source.repository_id,
        "base_branch":source.base_branch, "commit":source.expected_commit_sha,
        "url":receipt.url, "head_sha":receipt.head_sha, "branch":receipt.branch,
        "state":receipt.state,
    }))
}

pub(super) fn check_receipt(repository: &str, branch: &str, receipt: &Receipt) -> Result<()> {
    let prefix = format!("https://github.com/{repository}/pull/");
    let valid_url = receipt.url.strip_prefix(&prefix).is_some_and(|number| {
        number
            .parse::<u64>()
            .is_ok_and(|id| id > 0 && id.to_string() == number)
    });
    if !valid_url
        || receipt.branch != branch
        || !oid(&receipt.head_sha)
        || !matches!(
            receipt.state.as_str(),
            "draft" | "open" | "closed" | "merged"
        )
    {
        return Err(Error::conflict(
            "Pull request receipt differs from the reviewed destination.",
        ));
    }
    Ok(())
}
