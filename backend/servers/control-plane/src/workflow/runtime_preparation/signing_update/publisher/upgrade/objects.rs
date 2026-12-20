//! Validate the complete root tree and the GitHub App signature before writing a ref.
use super::{Status, Upgrade, Value, changed, confirm_base, json, sha, unavailable};
use ayni_orchestrator_events::task_publication::PublicationCommand;
use sha1::{Digest as _, Sha1};
use std::collections::BTreeMap;

const LOCK: &str = ".ayni.lock";
type Tree = BTreeMap<String, (String, String, String)>;

fn blob(lock: &str) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", lock.len()));
    hash.update(lock);
    format!("{:x}", hash.finalize())
}

fn entries(tree: &Value, id: &str) -> Result<Tree, Status> {
    if sha(&tree["sha"])? != id || tree["truncated"] != false {
        return Err(changed());
    }
    let mut result = Tree::new();
    for item in tree["tree"].as_array().ok_or_else(unavailable)? {
        let path = item["path"].as_str().ok_or_else(unavailable)?;
        let entry = (
            item["type"].as_str().ok_or_else(unavailable)?.into(),
            item["mode"].as_str().ok_or_else(unavailable)?.into(),
            sha(&item["sha"])?.into(),
        );
        if path.is_empty() || path.contains('/') || result.insert(path.to_owned(), entry).is_some()
        {
            return Err(changed());
        }
    }
    Ok(result)
}

impl Upgrade<'_> {
    async fn read_tree(&self, id: &str) -> Result<Tree, Status> {
        let tree = self
            .publisher
            .get(&["git", "trees", id])
            .await?
            .ok_or_else(unavailable)?;
        entries(&tree, id)
    }

    pub(super) async fn expected_tree(&self) -> Result<Tree, Status> {
        let base = self
            .publisher
            .get(&["git", "commits", self.change.commit])
            .await?
            .ok_or_else(unavailable)?;
        if sha(&base["sha"])? != self.change.commit
            || sha(&base["tree"]["sha"])? != self.change.tree
        {
            return Err(changed());
        }
        let mut expected = self.read_tree(self.change.tree).await?;
        let (kind, mode, old) = expected.get_mut(LOCK).ok_or_else(changed)?;
        let replacement = blob(self.change.lock);
        if kind != "blob" || mode != "100644" || *old == replacement {
            return Err(changed());
        }
        *old = replacement;
        Ok(expected)
    }

    fn message(&self) -> PublicationCommand {
        PublicationCommand {
            title: self.review.title.clone(),
            author_name: self.review.bot_login.clone(),
            author_email: format!(
                "{}+{}@users.noreply.github.com",
                self.review.bot_user_id, self.review.bot_login
            ),
            ..Default::default()
        }
    }

    pub(super) async fn create_commit(&self, expected: &Tree) -> Result<String, Status> {
        let p = self.publisher;
        confirm_base(p, &self.change).await?;
        let result = p.post(&["git", "trees"], json!({
            "base_tree": self.change.tree,
            "tree": [{"path": LOCK, "mode":"100644", "type":"blob", "content": self.change.lock}]
        })).await?;
        let tree = sha(&result["sha"])?;
        if tree == self.change.tree || &self.read_tree(tree).await? != expected {
            return Err(changed());
        }
        // Supplying author, committer or signature would disable GitHub App signing.
        let commit = p.post(&["git", "commits"], json!({
            "tree": tree, "parents": [self.change.commit], "message": self.message().signed_message()
        })).await?;
        let head = sha(&commit["sha"])?;
        self.verify_commit(head, Some(tree), expected).await?;
        Ok(head.into())
    }

    pub(super) async fn verify_commit(
        &self,
        head: &str,
        created_tree: Option<&str>,
        expected: &Tree,
    ) -> Result<(), Status> {
        let p = self.publisher;
        let commit = p
            .get(&["git", "commits", head])
            .await?
            .ok_or_else(unavailable)?;
        let tree = sha(&commit["tree"]["sha"])?;
        if sha(&commit["sha"])? != head
            || tree == self.change.tree
            || !matches!(commit["parents"].as_array().map(Vec::as_slice), Some([parent]) if parent["sha"] == self.change.commit)
            || !self.signed(&commit, tree)
        {
            return Err(changed());
        }
        match created_tree {
            Some(id) if tree != id => return Err(changed()),
            None if &self.read_tree(tree).await? != expected => return Err(changed()),
            _ => {}
        }
        let attributed = p.get(&["commits", head]).await?.ok_or_else(unavailable)?;
        if sha(&attributed["sha"])? != head || !self.bot(&attributed["author"]) {
            return Err(changed());
        }
        Ok(())
    }

    fn signed(&self, commit: &Value, tree: &str) -> bool {
        let verification = &commit["verification"];
        let Some((headers, message)) = verification["payload"]
            .as_str()
            .and_then(|text| text.split_once("\n\n"))
        else {
            return false;
        };
        let fields = headers.lines().collect::<Vec<_>>();
        let [root, parent, author, committer] = fields.as_slice() else {
            return false;
        };
        let command = self.message();
        let expected = command.signed_message();
        let expected = expected.trim_end_matches('\n');
        verification["verified"] == true
            && verification["reason"] == "valid"
            && verification["signature"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
            && commit["author"]["name"] == command.author_name
            && commit["author"]["email"] == command.author_email
            && commit["message"]
                .as_str()
                .is_some_and(|text| text.trim_end_matches('\n') == expected)
            && *root == format!("tree {tree}")
            && *parent == format!("parent {}", self.change.commit)
            && author.starts_with(&format!(
                "author {} <{}> ",
                command.author_name, command.author_email
            ))
            && committer.starts_with("committer ")
            && message.trim_end_matches('\n') == expected
    }
}
