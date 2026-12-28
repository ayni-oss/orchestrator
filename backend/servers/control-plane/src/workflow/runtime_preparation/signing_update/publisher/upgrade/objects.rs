//! Validate the complete tree and the GitHub App signature before writing a ref.
use super::{Draft, Edit, Status, Value, builder, changed, confirm_base, json, sha, unavailable};
use ayni_orchestrator_events::task_publication::PublicationCommand;
use sha1::{Digest as _, Sha1};
use std::collections::BTreeMap;

const LOCK: &str = ".ayni.lock";
type Entry = (String, String, String);
type Tree = BTreeMap<String, Entry>;

// A nested edit changes the object ID of every ancestor. Retain all other
// entries at every level, including mode and object ID, for exact comparison.
#[derive(PartialEq, Eq)]
pub(super) struct Scope {
    siblings: Vec<Tree>,
    file: Option<Entry>,
}

fn blob(contents: &str) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", contents.len()));
    hash.update(contents);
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

impl Draft<'_> {
    const fn file(&self) -> (&'static str, &str) {
        match self.edit {
            Edit::ReplaceLock(_) => (LOCK, self.change.lock),
            Edit::AddWorkflow(_) => (builder::PATH, builder::WORKFLOW),
        }
    }

    async fn read_tree(&self, id: &str) -> Result<Tree, Status> {
        let tree = self
            .publisher
            .get(&["git", "trees", id])
            .await?
            .ok_or_else(unavailable)?;
        entries(&tree, id)
    }

    async fn scope(&self, root: &str) -> Result<Scope, Status> {
        let mut path = self.file().0.split('/');
        let leaf = path.next_back().ok_or_else(changed)?;
        let mut tree = self.read_tree(root).await?;
        let mut siblings = Vec::new();
        for dir in path {
            let (kind, mode, next) = tree.remove(dir).ok_or_else(changed)?;
            if kind != "tree" || mode != "040000" {
                return Err(changed());
            }
            siblings.push(tree);
            tree = self.read_tree(&next).await?;
        }
        let file = tree.remove(leaf);
        siblings.push(tree);
        Ok(Scope { siblings, file })
    }

    pub(super) async fn expected_tree(&self) -> Result<Scope, Status> {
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
        let mut expected = self.scope(self.change.tree).await?;
        let replacement = blob(self.file().1);
        match (&self.edit, &expected.file) {
            (Edit::ReplaceLock(_), Some((kind, mode, old)))
                if kind == "blob" && mode == "100644" && *old != replacement => {}
            (Edit::AddWorkflow(_), None) => {}
            _ => return Err(changed()),
        }
        expected.file = Some(("blob".into(), "100644".into(), replacement));
        Ok(expected)
    }

    fn message(&self) -> PublicationCommand {
        PublicationCommand {
            title: self.title.into(),
            author_name: self.bot_login.into(),
            author_email: format!(
                "{}+{}@users.noreply.github.com",
                self.bot_user_id, self.bot_login
            ),
            ..Default::default()
        }
    }

    pub(super) async fn create_commit(&self, expected: &Scope) -> Result<String, Status> {
        let p = self.publisher;
        let (path, contents) = self.file();
        confirm_base(p, &self.change).await?;
        let result = p
            .post(
                &["git", "trees"],
                json!({
                    "base_tree": self.change.tree,
                    "tree": [{"path": path, "mode":"100644", "type":"blob", "content": contents}]
                }),
            )
            .await?;
        let tree = sha(&result["sha"])?;
        if tree == self.change.tree || &self.scope(tree).await? != expected {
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
        expected: &Scope,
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
            None if &self.scope(tree).await? != expected => return Err(changed()),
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
