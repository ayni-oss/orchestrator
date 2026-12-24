use super::*;
use sha1::{Digest as _, Sha1};

const GITHUB: &str = "5555555555555555555555555555555555555555";
const WORKFLOWS: &str = "6666666666666666666666666666666666666666";
const NEW_GITHUB: &str = "7777777777777777777777777777777777777777";
const NEW_WORKFLOWS: &str = "8888888888888888888888888888888888888888";

fn proposal() -> BuilderSigning {
    BuilderSigning {
        source: Some(v1::ReviewRepositoryUpgradeRequest {
            expected_commit_sha: builder::RELEASE_COMMIT.into(),
            base_branch: "main".into(),
            ..Default::default()
        }),
        repository: builder::REPOSITORY.into(),
        provider_repository_id: builder::REPOSITORY_ID,
        branch: BRANCH.into(),
        title: builder::TITLE.into(),
        bot_login: BOT.into(),
        bot_user_id: 17,
        path: builder::PATH.into(),
        workflow: builder::WORKFLOW.into(),
        workflow_digest: sha256_fingerprint(builder::WORKFLOW),
        release_version: ADMITTED_AYNI_VERSION.into(),
        release_commit: builder::RELEASE_COMMIT.into(),
        executor_image: builder::EXECUTOR_IMAGE.into(),
    }
}

fn directory(sha: &str, name: &str, child: &str) -> Value {
    json!({"sha":sha, "truncated":false, "tree":[
        {"path":name,"mode":"040000","type":"tree","sha":child},
        {"path":"README.md","mode":"100644","type":"blob","sha":BLOB},
    ]})
}

fn nested() -> Fixture {
    let mut f = Fixture::new(Target {
        repository: builder::REPOSITORY,
        repository_id: builder::REPOSITORY_ID,
        base: "main",
        commit: builder::RELEASE_COMMIT,
        title: builder::TITLE,
        path: builder::PATH,
        contents: builder::WORKFLOW,
    });
    let object = format!("blob {}\0{}", builder::WORKFLOW.len(), builder::WORKFLOW);
    let hash = format!("{:x}", Sha1::digest(object));
    let release = json!({"path":"release.yml","mode":"100644","type":"blob","sha":BLOB});
    let workflow =
        json!({"path":"sign-release-builder.yml","mode":"100644","type":"blob","sha":hash});
    f.subtrees = BTreeMap::from([
        (TREE, directory(TREE, ".github", GITHUB)),
        (GITHUB, directory(GITHUB, "workflows", WORKFLOWS)),
        (
            WORKFLOWS,
            json!({"sha":WORKFLOWS, "truncated":false,"tree":[release]}),
        ),
        (NEW_TREE, directory(NEW_TREE, ".github", NEW_GITHUB)),
        (
            NEW_GITHUB,
            directory(NEW_GITHUB, "workflows", NEW_WORKFLOWS),
        ),
        (
            NEW_WORKFLOWS,
            json!({"sha":NEW_WORKFLOWS, "truncated":false,"tree":[release,workflow]}),
        ),
    ]);
    f
}

#[tokio::test]
async fn signed_workflow_draft_recovers_only_the_reviewed_head_and_content() -> TestResult {
    let (publisher, state) = serve(nested()).await?;
    let review = proposal();
    let draft = Draft::builder(&publisher, &review, TREE)?;
    let receipt = draft.publish().await?;
    assert_eq!(receipt.url, "https://github.com/ayni-oss/ayni/pull/7");
    assert_eq!(receipt.state, "draft");
    assert_eq!(receipt.head_sha, HEAD);
    assert_eq!(draft.publish().await?, receipt);
    state.lock().await.base = BASE;
    assert!(draft.publish().await.is_err());
    state.lock().await.base = builder::RELEASE_COMMIT;
    state.lock().await.pull.as_mut().ok_or("missing pull")?["base"]["sha"] = json!(BASE);
    assert!(draft.publish().await.is_err());
    {
        let mut f = state.lock().await;
        f.pull.as_mut().ok_or("missing pull")?["base"]["sha"] = json!(builder::RELEASE_COMMIT);
        f.subtrees.get_mut(NEW_WORKFLOWS).ok_or("missing tree")?["tree"][1]["sha"] = json!(HEAD);
    }
    assert!(draft.publish().await.is_err());
    assert_eq!(
        state.lock().await.writes,
        ["/git/trees", "/git/commits", "/git/refs", "/pulls"]
    );
    Ok(())
}

#[tokio::test]
async fn only_the_fixed_workflow_can_be_added_at_the_release_commit() -> TestResult {
    let (publisher, state) = serve(nested()).await?;
    let mut review = proposal();
    review.path = ".github/workflows/release.yml".into();
    assert!(Draft::builder(&publisher, &review, TREE).is_err());
    review = proposal();
    review.workflow.push_str("\n# edit\n");
    review.workflow_digest = sha256_fingerprint(&review.workflow);
    assert!(Draft::builder(&publisher, &review, TREE).is_err());
    review = proposal();
    review
        .source
        .as_mut()
        .ok_or("missing source")?
        .expected_commit_sha = BASE.into();
    assert!(Draft::builder(&publisher, &review, TREE).is_err());
    let review = proposal();
    let draft = Draft::builder(&publisher, &review, TREE)?;
    for (tree, field, invalid) in [
        (TREE, "/tree/0/mode", json!("120000")),
        (GITHUB, "/tree/0/type", json!("blob")),
        (WORKFLOWS, "/tree/0/path", json!("sign-release-builder.yml")),
        (WORKFLOWS, "/truncated", json!(true)),
    ] {
        let mut f = nested();
        let target = f.subtrees.get_mut(tree).ok_or("missing tree")?;
        *target.pointer_mut(field).ok_or("missing field")? = invalid;
        *state.lock().await = f;
        assert!(draft.publish().await.is_err());
        assert!(state.lock().await.writes.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn every_ancestor_and_sibling_is_checked_before_signing() -> TestResult {
    let (publisher, state) = serve(nested()).await?;
    let review = proposal();
    let draft = Draft::builder(&publisher, &review, TREE)?;
    for (tree, field, invalid) in [
        (NEW_TREE, "/tree/1/sha", json!(HEAD)),
        (NEW_GITHUB, "/tree/1/mode", json!("100755")),
        (NEW_GITHUB, "/tree/0/type", json!("blob")),
        (NEW_WORKFLOWS, "/tree/0/sha", json!(HEAD)),
        (NEW_WORKFLOWS, "/tree/1/mode", json!("100755")),
        (NEW_WORKFLOWS, "/tree/1/type", json!("tree")),
        (NEW_WORKFLOWS, "/tree/1/sha", json!(HEAD)),
    ] {
        let mut f = nested();
        let target = f.subtrees.get_mut(tree).ok_or("missing tree")?;
        *target.pointer_mut(field).ok_or("missing field")? = invalid;
        *state.lock().await = f;
        assert!(draft.publish().await.is_err());
        assert_eq!(state.lock().await.writes, ["/git/trees"]);
    }
    Ok(())
}
