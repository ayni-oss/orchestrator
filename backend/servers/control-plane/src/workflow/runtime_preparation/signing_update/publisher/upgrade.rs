//! Publish one reviewed lock without giving a coding worker repository write access.
mod objects;
#[cfg(test)]
mod tests;

use super::{Change, Method, PUBLICATION, Publisher, confirm_base, sha, unavailable, v1};
use ayni_core::sha256_fingerprint;
use ayni_orchestrator_events::task_publication::{base_branch, oid};
use serde_json::{Value, json};
use tonic::Status;
use v1::{OpenRepositoryUpgradeResponse as Receipt, RepositoryUpgrade};
use zeroize::Zeroizing;

pub(in crate::workflow::runtime_preparation) async fn open(
    review: &RepositoryUpgrade,
    tree: &str,
    lock: &str,
    token: Zeroizing<String>,
) -> Result<Receipt, Status> {
    let _guard = PUBLICATION.lock().await;
    let publisher = Publisher::new(&review.repository, token)?;
    Upgrade::new(&publisher, review, tree, lock)?
        .publish()
        .await
}

struct Upgrade<'a> {
    publisher: &'a Publisher,
    review: &'a RepositoryUpgrade,
    change: Change<'a>,
}

fn changed() -> Status {
    Status::aborted("The branch or pull request differs from the reviewed Ayni upgrade.")
}

impl<'a> Upgrade<'a> {
    fn new(
        publisher: &'a Publisher,
        review: &'a RepositoryUpgrade,
        tree: &'a str,
        lock: &'a str,
    ) -> Result<Self, Status> {
        let source = review.source.as_ref().ok_or_else(changed)?;
        let base = &source.base_branch;
        if !oid(tree)
            || !oid(&source.expected_commit_sha)
            || base == &review.branch
            || [base, &review.branch]
                .iter()
                .any(|name| base_branch(&format!("refs/heads/{name}")).is_none())
            || review.proposed_lock_digest != sha256_fingerprint(lock)
        {
            return Err(changed());
        }
        Ok(Self {
            publisher,
            review,
            change: Change {
                repository: &review.repository,
                repository_id: review.provider_repository_id,
                base,
                commit: &source.expected_commit_sha,
                tree,
                policy: "",
                lock,
            },
        })
    }

    async fn publish(&self) -> Result<Receipt, Status> {
        let p = self.publisher;
        p.verify_repository(&self.change).await?;
        let pull = self.lookup().await?;
        let branch = p.head(&self.review.branch).await?;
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
                        "ref":format!("refs/heads/{}", self.review.branch), "sha":head
                    }),
                )
                .await;
            if let Err(error) = creation
                && p.head(&self.review.branch).await?.as_ref() != Some(&head)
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
        if p.head(&self.review.branch).await?.as_deref() != Some(head) {
            return Err(changed());
        }
        let body = format!(
            "Refreshes only `.ayni.lock` from Ayni {} to {} at `{}`.\n\nReview the regenerated lock before merging. Runtime preparation requires a separate approval after inspection.",
            self.review.from_version, self.review.to_version, self.change.commit
        );
        let result = p.post(&["pulls"], json!({
            "title": self.review.title, "base": self.change.base, "head": self.review.branch,
            "body": body, "draft": true, "maintainer_can_modify": false
        })).await;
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
        let head = format!("{owner}:{}", self.review.branch);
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
            [pull] => self.receipt(pull).map(Some),
            _ => Err(changed()),
        }
    }

    fn bot(&self, value: &Value) -> bool {
        value["type"] == "Bot"
            && value["login"] == self.review.bot_login
            && value["id"] == self.review.bot_user_id
    }

    fn receipt(&self, pull: &Value) -> Result<Receipt, Status> {
        let number = pull["number"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or_else(unavailable)?;
        if pull["title"] != self.review.title
            || !self.bot(&pull["user"])
            || pull["head"]["ref"] != self.review.branch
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
            branch: self.review.branch.clone(),
            state: state.into(),
        })
    }
}
