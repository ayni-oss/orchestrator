//! GitHub receives the exact candidate tree and the reviewed message. App
//! authentication supplies identity and signature. This module never writes refs.
use super::{Configuration, Prepared, Result, git, github};
use ayni_orchestrator_events::task_publication::{PublicationCommand, oid};
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use std::str;

#[derive(Serialize)]
struct TreeEntry {
    path: String,
    mode: String,
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(flatten)]
    edit: BlobEdit,
}

// GitHub accepts either content or a SHA. Only a null SHA deletes a path.
#[derive(Serialize)]
#[serde(untagged)]
enum BlobEdit {
    Write { content: String },
    Delete { sha: () },
}

#[derive(Serialize)]
struct TreeRequest {
    base_tree: String,
    tree: Vec<TreeEntry>,
}

// GitHub's verified bot-signing contract forbids custom identity and signature fields.
#[derive(Serialize)]
struct CommitRequest<'a> {
    message: &'a str,
    tree: &'a str,
    parents: [&'a str; 1],
}

#[derive(Deserialize)]
struct Identity {
    sha: String,
}

#[derive(Deserialize)]
struct Person {
    name: String,
    email: String,
}

#[derive(Deserialize)]
struct Verification {
    verified: bool,
    reason: String,
    signature: String,
    payload: String,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
    tree: Identity,
    parents: Vec<Identity>,
    author: Person,
    message: String,
    verification: Verification,
}

#[derive(Deserialize)]
struct Actor {
    login: String,
    id: u64,
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct Attributed {
    sha: String,
    author: Actor,
}

fn endpoint(c: &Configuration, path: &str) -> String {
    format!(
        "{}/repos/{}/{}/{}",
        c.api.trim_end_matches('/'),
        c.owner,
        c.name,
        path
    )
}

async fn object<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T> {
    let response = request
        .send()
        .await
        .map_err(|_| "publication object response unavailable")?;
    let bytes = github::bytes(response, 1024 * 1024).await?;
    serde_json::from_slice(&bytes).map_err(|_| "publication object response invalid".into())
}

async fn tree_input(prepared: &Prepared, source: &str) -> Result<TreeRequest> {
    let root = &prepared.root;
    let base = git::git(
        root,
        &["rev-parse", "--verify", &format!("{source}^{{tree}}")],
        None,
    )
    .await?;
    let base_tree = str::from_utf8(&base)?.trim().to_owned();
    let changes = git::git(
        root,
        &[
            "diff-index",
            "--cached",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            source,
            "--",
        ],
        None,
    )
    .await?;
    let mut fields = changes
        .strip_suffix(&[0])
        .ok_or("invalid tree listing")?
        .split(|byte| *byte == 0);
    let mut tree = Vec::new();
    while let Some(header) = fields.next() {
        let path = str::from_utf8(fields.next().ok_or("missing tree path")?)?;
        let parts: Vec<_> = str::from_utf8(header)?.split(' ').collect();
        if path.is_empty() || tree.len() >= 16 {
            return Err("unsupported publication entry".into());
        }
        let (mode, edit) = match parts.as_slice() {
            [":100644", "000000", _, _, "D"] => ("100644", BlobEdit::Delete { sha: () }),
            [_, mode @ ("100644" | "100755"), _, blob, "A" | "M"] if oid(blob) => {
                let content = git::git(root, &["cat-file", "blob", blob], None).await?;
                // Each reviewed file is bounded independently. A later repair
                // can retain an earlier round's edits in its cumulative patch.
                if content.len() > 32 * 1024 || content.contains(&0) {
                    return Err("publication blob exceeds reviewed worker scope".into());
                }
                (
                    *mode,
                    BlobEdit::Write {
                        content: String::from_utf8(content)?,
                    },
                )
            }
            _ => return Err("unsupported publication entry".into()),
        };
        tree.push(TreeEntry {
            path: path.into(),
            mode: mode.into(),
            kind: "blob",
            edit,
        });
    }
    if tree.is_empty() || !oid(&base_tree) {
        return Err("empty or invalid candidate tree".into());
    }
    Ok(TreeRequest { base_tree, tree })
}

pub(super) async fn create(
    http: &Client,
    c: &Configuration,
    prepared: &Prepared,
    command: &PublicationCommand,
) -> Result<String> {
    let tree = tree_input(prepared, &command.source_commit).await?;
    let result: Identity =
        object(github::request(http, c, Method::POST, &endpoint(c, "git/trees")).json(&tree))
            .await?;
    if result.sha != prepared.tree {
        return Err("publication tree mismatch".into());
    }
    let body = CommitRequest {
        message: &command.commit_message,
        tree: &prepared.tree,
        parents: [&command.source_commit],
    };
    let result: Identity =
        object(github::request(http, c, Method::POST, &endpoint(c, "git/commits")).json(&body))
            .await?;
    if !oid(&result.sha) {
        return Err("publication object identity invalid".into());
    }
    Ok(result.sha)
}

fn verified(
    commit: &Commit,
    attributed: &Attributed,
    command: &PublicationCommand,
    sha: &str,
    tree: &str,
) -> bool {
    let Some(app) = &command.app else {
        return false;
    };
    commit.sha == sha
        && attributed.sha == sha
        && commit.tree.sha == tree
        && matches!(commit.parents.as_slice(),[parent] if parent.sha==command.source_commit)
        && attributed.author.kind == "Bot"
        && attributed.author.login == app.bot_login
        && attributed.author.id.to_string() == app.bot_user_id
        && commit.author.name == app.bot_login
        && commit.author.email == app.email()
        && command.author_name == app.bot_login
        && command.author_email == app.email()
        && command.commit_message == command.signed_message()
        && commit.message.trim_end_matches('\n') == command.commit_message.trim_end_matches('\n')
        && commit.verification.verified
        && commit.verification.reason == "valid"
        && !commit.verification.signature.trim().is_empty()
}

// Restore the exact signed Git object for transport with --force-with-lease.
// The GitHub object ID is authoritative. Never synthesize a replacement commit.
async fn restore(prepared: &Prepared, commit: &Commit, command: &PublicationCommand) -> Result {
    let (headers, message) = commit
        .verification
        .payload
        .split_once("\n\n")
        .ok_or("missing signed payload")?;
    let fields: Vec<_> = headers.lines().collect();
    let [tree, parent, author, committer] = fields.as_slice() else {
        return Err("unexpected signed headers".into());
    };
    if *tree != format!("tree {}", prepared.tree)
        || *parent != format!("parent {}", command.source_commit)
        || !author.starts_with(&format!(
            "author {} <{}> ",
            command.author_name, command.author_email
        ))
        || !committer.starts_with("committer ")
        || message.trim_end_matches('\n') != command.commit_message.trim_end_matches('\n')
    {
        return Err("signed payload differs from reviewed commit".into());
    }
    let signature = commit
        .verification
        .signature
        .trim_end_matches('\n')
        .replace('\n', "\n ");
    for suffix in ["", "\n "] {
        let object = format!("{headers}\ngpgsig {signature}{suffix}\n\n{message}");
        let result = git::git(
            &prepared.root,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            Some(object.as_bytes()),
        )
        .await?;
        if str::from_utf8(&result)?.trim() == commit.sha {
            return Ok(());
        }
    }
    Err("signed Git object did not match GitHub identity".into())
}

pub(super) async fn verify(
    http: &Client,
    c: &Configuration,
    prepared: &Prepared,
    command: &PublicationCommand,
    sha: &str,
) -> Result {
    if !oid(sha) {
        return Err("invalid commit identity".into());
    }
    let commit: Commit = object(github::request(
        http,
        c,
        Method::GET,
        &endpoint(c, &format!("git/commits/{sha}")),
    ))
    .await?;
    let attribution: Attributed = object(github::request(
        http,
        c,
        Method::GET,
        &endpoint(c, &format!("commits/{sha}")),
    ))
    .await?;
    if !verified(&commit, &attribution, command, sha, &prepared.tree) {
        return Err("GitHub signature or bot identity mismatch".into());
    }
    restore(prepared, &commit, command).await
}

#[cfg(test)]
#[path = "object_tests.rs"]
mod tests;
