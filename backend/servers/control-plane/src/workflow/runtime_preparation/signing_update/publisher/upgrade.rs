//! Signed, single-file setup drafts. Neither path grants a coding worker write access.
mod objects;
#[cfg(test)]
mod tests;

use super::{Change, Method, PUBLICATION, Publisher, confirm_base, sha, unavailable, v1};
use crate::builder_signing as builder;
use ayni_core::sha256_fingerprint;
use ayni_orchestrator_events::{
    runtime_preparation::ADMITTED_AYNI_VERSION,
    task_publication::{base_branch, oid},
};
use serde_json::{Value, json};
use tonic::Status;
use v1::{BuilderSigning, OpenRepositoryUpgradeResponse as Receipt, RepositoryUpgrade};
use zeroize::Zeroizing;

pub(in crate::workflow::runtime_preparation) async fn open(
    review: &RepositoryUpgrade,
    tree: &str,
    lock: &str,
    token: Zeroizing<String>,
) -> Result<Receipt, Status> {
    let _guard = PUBLICATION.lock().await;
    let publisher = Publisher::new(&review.repository, token)?;
    Draft::lock(&publisher, review, tree, lock)?.publish().await
}

pub(in crate::workflow::runtime_preparation) async fn open_builder(
    review: &BuilderSigning,
    tree: &str,
    token: Zeroizing<String>,
) -> Result<Receipt, Status> {
    let _guard = PUBLICATION.lock().await;
    let publisher = Publisher::new(&review.repository, token)?;
    Draft::builder(&publisher, review, tree)?.publish().await
}

// Each variant fixes its own path, edit type and body. There is deliberately
// no caller-selected path or general-purpose file publication request.
enum Edit<'a> {
    ReplaceLock(&'a RepositoryUpgrade),
    AddWorkflow(&'a BuilderSigning),
}

struct Draft<'a> {
    publisher: &'a Publisher,
    change: Change<'a>,
    branch: &'a str,
    title: &'a str,
    bot_login: &'a str,
    bot_user_id: u64,
    edit: Edit<'a>,
}

fn changed() -> Status {
    Status::aborted("The branch or pull request differs from the reviewed Ayni change.")
}

fn target<'a>(
    source: &'a v1::ReviewRepositoryUpgradeRequest,
    repository: &'a str,
    repository_id: u64,
    tree: &'a str,
    branch: &str,
    lock: &'a str,
) -> Result<Change<'a>, Status> {
    let base = source.base_branch.as_str();
    if !oid(tree)
        || !oid(&source.expected_commit_sha)
        || base == branch
        || [base, branch]
            .iter()
            .any(|name| base_branch(&format!("refs/heads/{name}")).is_none())
    {
        return Err(changed());
    }
    Ok(Change {
        repository,
        repository_id,
        base,
        commit: &source.expected_commit_sha,
        tree,
        policy: "",
        lock,
    })
}

impl<'a> Draft<'a> {
    fn lock(
        publisher: &'a Publisher,
        review: &'a RepositoryUpgrade,
        tree: &'a str,
        lock: &'a str,
    ) -> Result<Self, Status> {
        let source = review.source.as_ref().ok_or_else(changed)?;
        if review.proposed_lock_digest != sha256_fingerprint(lock) {
            return Err(changed());
        }
        Ok(Self {
            publisher,
            change: target(
                source,
                &review.repository,
                review.provider_repository_id,
                tree,
                &review.branch,
                lock,
            )?,
            branch: &review.branch,
            title: &review.title,
            bot_login: &review.bot_login,
            bot_user_id: review.bot_user_id,
            edit: Edit::ReplaceLock(review),
        })
    }

    fn builder(
        publisher: &'a Publisher,
        review: &'a BuilderSigning,
        tree: &'a str,
    ) -> Result<Self, Status> {
        let source = review.source.as_ref().ok_or_else(changed)?;
        if review.repository != builder::REPOSITORY
            || review.provider_repository_id != builder::REPOSITORY_ID
            || source.base_branch != "main"
            || source.expected_commit_sha != builder::RELEASE_COMMIT
            || review.release_version != ADMITTED_AYNI_VERSION
            || review.title != builder::TITLE
            || review.release_commit != builder::RELEASE_COMMIT
            || review.executor_image != builder::EXECUTOR_IMAGE
            || review.path != builder::PATH
            || review.workflow != builder::WORKFLOW
            || review.workflow_digest != sha256_fingerprint(builder::WORKFLOW)
        {
            return Err(changed());
        }
        Ok(Self {
            publisher,
            change: target(
                source,
                &review.repository,
                review.provider_repository_id,
                tree,
                &review.branch,
                "",
            )?,
            branch: &review.branch,
            title: &review.title,
            bot_login: &review.bot_login,
            bot_user_id: review.bot_user_id,
            edit: Edit::AddWorkflow(review),
        })
    }

    fn body(&self) -> String {
        match self.edit {
            Edit::ReplaceLock(review) => format!(
                "Refreshes only `.ayni.lock` from Ayni {} to {} at `{}`.\n\nReview the regenerated lock before merging. Runtime preparation requires a separate approval after inspection.",
                review.from_version, review.to_version, self.change.commit
            ),
            Edit::AddWorkflow(review) => format!(
                concat!(
                    "Adds a manual workflow to verify the published Ayni {} builder and sign ",
                    "the pinned Linux amd64, arm64 and index digests with Cosign. It compares ",
                    "each image's executable with the attested release archive before signing.\n\n",
                    "Release commit `{}`\n\nArm64 builder `{}`\n\n",
                    "The draft changes only `{}`. The signed commit and file contents were ",
                    "checked against the reviewed base. Opening this draft does not dispatch ",
                    "the workflow or rebuild the release. A maintainer must run the workflow ",
                    "separately to validate signing."
                ),
                review.release_version,
                review.release_commit,
                review.executor_image,
                builder::PATH
            ),
        }
    }

    async fn publish(&self) -> Result<Receipt, Status> {
        let p = self.publisher;
        p.verify_repository(&self.change).await?;
        let pull = self.lookup().await?;
        let branch = p.head(self.branch).await?;
        let tree = self.expected_tree().await?;
        if let Some(receipt) = pull {
            // A closed PR can outlive its branch. Never recreate either one.
            if branch.as_ref().map_or_else(
                || matches!(receipt.state.as_str(), "draft" | "open"),
                |head| *head != receipt.head_sha,
            ) {
                return Err(changed());
            }
            self.verify_commit(&receipt.head_sha, None, &tree).await?;
            return Ok(receipt);
        }
        confirm_base(p, &self.change).await?;
        let head = if let Some(head) = branch {
            // Reconcile an interrupted write without minting another signed object.
            self.verify_commit(&head, None, &tree).await?;
            head
        } else {
            let head = self.create_commit(&tree).await?;
            confirm_base(p, &self.change).await?;
            let creation = p
                .post(
                    &["git", "refs"],
                    json!({
                        "ref":format!("refs/heads/{}", self.branch), "sha":head
                    }),
                )
                .await;
            if let Err(error) = creation
                && p.head(self.branch).await?.as_ref() != Some(&head)
            {
                return Err(error);
            }
            head
        };
        self.create_pull(&head).await
    }

    async fn create_pull(&self, head: &str) -> Result<Receipt, Status> {
        let p = self.publisher;
        confirm_base(p, &self.change).await?;
        if p.head(self.branch).await?.as_deref() != Some(head) {
            return Err(changed());
        }
        let result = p
            .post(
                &["pulls"],
                json!({
                    "title": self.title, "base": self.change.base, "head": self.branch,
                    "body": self.body(), "draft": true, "maintainer_can_modify": false
                }),
            )
            .await;
        let receipt = match result {
            Ok(value) => {
                let receipt = self.receipt(&value)?;
                if receipt.state != "draft" || value["base"]["sha"] != self.change.commit {
                    return Err(changed());
                }
                receipt
            }
            Err(error) => self.lookup().await?.ok_or(error)?,
        };
        if receipt.head_sha != head {
            return Err(changed());
        }
        Ok(receipt)
    }

    async fn lookup(&self) -> Result<Option<Receipt>, Status> {
        let owner = self
            .change
            .repository
            .split_once('/')
            .ok_or_else(changed)?
            .0;
        let head = format!("{owner}:{}", self.branch);
        // Check the base locally so a retargeted PR cannot look like an unused branch.
        let pulls = self
            .publisher
            .request(
                Method::GET,
                &["pulls"],
                &[("head", &head), ("state", "all"), ("per_page", "2")],
                None,
            )
            .await?
            .ok_or_else(unavailable)?;
        match pulls.as_array().ok_or_else(unavailable)?.as_slice() {
            [] => Ok(None),
            [pull] => {
                let receipt = self.receipt(pull)?;
                // An active signing proposal depends on the exact release snapshot.
                // Historical receipts can still be recovered after merge.
                if matches!(self.edit, Edit::AddWorkflow(_))
                    && matches!(receipt.state.as_str(), "draft" | "open")
                {
                    if pull["base"]["sha"] != self.change.commit {
                        return Err(changed());
                    }
                    confirm_base(self.publisher, &self.change).await?;
                }
                Ok(Some(receipt))
            }
            _ => Err(changed()),
        }
    }

    fn bot(&self, value: &Value) -> bool {
        value["type"] == "Bot"
            && value["login"] == self.bot_login
            && value["id"] == self.bot_user_id
    }

    fn receipt(&self, pull: &Value) -> Result<Receipt, Status> {
        let number = pull["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(unavailable)?;
        if pull["title"] != self.title
            || !self.bot(&pull["user"])
            || pull["head"]["ref"] != self.branch
            || pull["base"]["ref"] != self.change.base
            || sha(&pull["base"]["sha"]).is_err()
            || pull["base"]["repo"]["id"] != self.change.repository_id
            || pull["head"]["repo"]["id"] != self.change.repository_id
        {
            return Err(changed());
        }
        let state = match pull["state"].as_str() {
            Some("open") if pull["draft"] == true => "draft",
            Some("open") if pull["draft"] == false => "open",
            Some("closed") if pull["merged_at"].is_string() => "merged",
            Some("closed") => "closed",
            _ => return Err(unavailable()),
        };
        Ok(Receipt {
            url: format!(
                "https://github.com/{}/pull/{number}",
                self.change.repository
            ),
            head_sha: sha(&pull["head"]["sha"])?.into(),
            branch: self.branch.into(),
            state: state.into(),
        })
    }
}
