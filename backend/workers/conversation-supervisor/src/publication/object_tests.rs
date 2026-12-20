use super::*;
use ayni_orchestrator_events::{task_execution::digest, task_publication::AppBinding};

fn bot() -> AppBinding {
    AppBinding {
        workspace_id: String::new(),
        catalog_repository_id: String::new(),
        repository: "https://github.com/fixture/repo.git".into(),
        bot_login: "ship[bot]".into(),
        bot_user_id: "1234".into(),
    }
}

#[test]
fn github_supplies_identity_and_signature() -> Result {
    let message = "feat(task): sample";
    let body = CommitRequest {
        message,
        tree: "tree",
        parents: ["base"],
    };
    assert_eq!(
        serde_json::to_value(body)?,
        serde_json::json!({"message":message,"tree":"tree","parents":["base"]})
    );
    Ok(())
}

#[tokio::test]
async fn cumulative_deletion_uses_a_null_sha_without_content() -> Result {
    let root = tempfile::tempdir()?;
    let (mut conf, mut command, pack) = git::tests::fixture(root.path())?;
    conf.fixture = false;
    conf.app = Some(bot());
    command.app = conf.app.clone();
    command.patch_digest = digest(command.patch.as_bytes());
    let first = git::prepare(&conf, &command, &pack).await?;
    git::git(
        &first.root,
        &["update-index", "--force-remove", "src/lib.rs"],
        None,
    )
    .await?;
    command.patch = String::from_utf8(
        git::git(
            &first.root,
            &["diff", "--cached", "--no-renames", &command.source_commit],
            None,
        )
        .await?,
    )?;
    command.patch_digest = digest(command.patch.as_bytes());
    let final_patch = git::prepare(&conf, &command, &pack).await?;
    assert_ne!(first.tree, final_patch.tree);
    let request = tree_input(&final_patch, &command.source_commit).await?;
    assert_eq!(
        serde_json::to_value(&request.tree)?,
        serde_json::json!([
            {"path":"publication-result.txt","mode":"100644","type":"blob","content":"accepted\n"},
            {"path":"src/lib.rs","mode":"100644","type":"blob","sha":null}
        ])
    );
    Ok(())
}

#[tokio::test]
async fn candidate_and_signed_payload_must_be_identical() -> Result {
    let root = tempfile::tempdir()?;
    let (mut conf, mut command, pack) = git::tests::fixture(root.path())?;
    let app = bot();
    conf.fixture = false;
    conf.app = Some(app.clone());
    command.app = conf.app.clone();
    command.title = "feat(tasks): accept reviewed patch".into();
    command.author_name = app.bot_login.clone();
    command.author_email = app.email();
    command.commit_message = command.signed_message();
    command.patch_digest = digest(command.patch.as_bytes());
    let prepared = git::prepare(&conf, &command, &pack).await?;
    assert!(prepared.commit.is_empty());
    let tree = tree_input(&prepared, &command.source_commit).await?;
    assert_eq!(tree.tree.len(), 1);
    assert_eq!(tree.tree[0].path, "publication-result.txt");
    assert_eq!(
        serde_json::to_value(&tree.tree[0])?["content"],
        "accepted\n"
    );
    let headers = format!(
        "tree {}\nparent {}\nauthor {} <{}> 1700000000 +0000\ncommitter GitHub <noreply@github.com> 1700000000 +0000",
        prepared.tree,
        command.source_commit,
        app.bot_login,
        app.email()
    );
    let message = &command.commit_message;
    let payload = format!("{headers}\n\n{message}");
    let signed = format!("{headers}\ngpgsig fixture\n signed\n\n{message}");
    let hash = git::git(
        &prepared.root,
        &["hash-object", "-t", "commit", "--stdin"],
        Some(signed.as_bytes()),
    )
    .await?;
    let sha = str::from_utf8(&hash)?.trim();
    let mut commit = Commit {
        sha: sha.into(),
        tree: Identity {
            sha: prepared.tree.clone(),
        },
        parents: vec![Identity {
            sha: command.source_commit.clone(),
        }],
        author: Person {
            name: app.bot_login.clone(),
            email: app.email(),
        },
        message: message.clone(),
        verification: Verification {
            verified: true,
            reason: "valid".into(),
            signature: "fixture\nsigned".into(),
            payload,
        },
    };
    let mut actor = Attributed {
        sha: sha.into(),
        author: Actor {
            login: app.bot_login,
            id: 1234,
            kind: "Bot".into(),
        },
    };
    let valid = |commit: &Commit, actor: &Attributed| {
        verified(commit, actor, &command, sha, &prepared.tree)
    };
    assert!(valid(&commit, &actor));
    restore(&prepared, &commit, &command).await?;
    assert_eq!(
        git::git(&prepared.root, &["cat-file", "commit", sha], None).await?,
        signed.as_bytes()
    );
    commit.verification.signature.push('!');
    assert!(restore(&prepared, &commit, &command).await.is_err());
    actor.author.id = 1235;
    assert!(!valid(&commit, &actor));
    actor.author.id = 1234;
    commit.verification.verified = false;
    assert!(!valid(&commit, &actor));
    commit.verification.verified = true;
    commit.tree.sha.clear();
    assert!(!valid(&commit, &actor));
    commit.tree.sha = prepared.tree.clone();
    commit.message.push_str("different");
    assert!(!valid(&commit, &actor));
    commit.message = message.clone();
    commit.parents.clear();
    assert!(!valid(&commit, &actor));
    Ok(())
}
