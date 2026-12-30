use super::super::super::{Args, State};
use super::*;
use ayni_core::sha256_fingerprint as hash;
use v1::{OpenRepositoryUpgradeResponse as Receipt, ReviewRepositoryUpgradeRequest as Review};

fn proposal() -> Upgrade {
    Upgrade {
        source: Some(Review {
            workspace_id: "workspace".into(),
            project_id: "project".into(),
            repository_id: "repo".into(),
            inspection_id: "inspection".into(),
            expected_connection_revision: 3,
            base_branch: "alpha".into(),
            expected_commit_sha: "a".repeat(40),
        }),
        repository: "team/tool".into(),
        provider_repository_id: 7,
        from_version: "0.17.1".into(),
        to_version: ADMITTED_AYNI_VERSION.into(),
        policy_digest: hash("policy"),
        lock_digest: hash("old"),
        lock_fingerprint: hash("old fingerprint"),
        proposed_lock_digest: hash("new"),
        proposed_lock_fingerprint: hash("new fingerprint"),
        branch: "chore/upgrade".into(),
        title: "chore(runtime): upgrade the managed lock".into(),
        bot_login: "team-app[bot]".into(),
        bot_user_id: 17,
    }
}

#[test]
fn only_version_mismatch_is_repairable_and_current_needs_no_write() -> Result<()> {
    let mut review = proposal();
    let request = review
        .source
        .clone()
        .ok_or_else(|| Error::invalid("Missing source."))?;
    let source = inspect::Source {
        repository: v1::Repository {
            id: request.repository_id.clone(),
            full_name: review.repository.clone(),
            provider_repository_id: review.provider_repository_id,
            ..Default::default()
        },
        revision: request.expected_connection_revision,
        branch: request.base_branch.clone(),
        commit: request.expected_commit_sha.clone(),
    };
    let input = v1::RepositoryInspectionResult {
        ayni_version: review.from_version.clone(),
        policy_digest: review.policy_digest.clone(),
        lock_digest: review.lock_digest.clone(),
        lock_fingerprint: review.lock_fingerprint.clone(),
        findings: vec![v1::RepositoryInspectionFinding {
            code: "ayni_version_unsupported".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(inspect::blocked(&input, false));
    assert!(preflight(&source, &input)?.is_none());
    let mut snapshot = setup::Snapshot {
        target: source,
        request,
        input,
    };
    check_review(&review, &snapshot)?;
    review.source.get_or_insert_default().base_branch = "main".into();
    assert!(check_review(&review, &snapshot).is_err());
    review.source = Some(snapshot.request.clone());
    review.policy_digest = hash("different policy");
    assert!(check_review(&review, &snapshot).is_err());
    let source = &snapshot.target;
    let input = &mut snapshot.input;
    input.findings[0].code = "trust_fingerprint_mismatch".into();
    assert!(preflight(source, input).is_err());
    input.ayni_version = ADMITTED_AYNI_VERSION.into();
    let blocked = preflight(source, input)?.unwrap_or_default();
    assert_eq!(blocked["static_blocked"], true);
    assert_eq!(blocked["findings"][0]["code"], "trust_fingerprint_mismatch");
    input.findings.clear();
    let current = preflight(source, input)?.unwrap_or_default();
    assert_eq!(current["state"], "already_current");
    assert_eq!(current["static_blocked"], false);
    assert_eq!(current["approvalRequired"], false);
    assert!(current.get("approvalDigest").is_none());
    input.ayni_version = "0.18.1".into();
    let patch = preflight(source, input)?.unwrap_or_default();
    assert_eq!(patch["state"], "already_current");
    assert_eq!(patch["version"], "0.18.1");
    Ok(())
}

fn args(input: &str) -> Result<Args> {
    Args::parse(input.split_whitespace().map(str::to_owned))
}

#[tokio::test]
async fn approval_binds_the_exact_change_and_resume_keeps_the_same_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let command = "repo upgrade team/tool --base alpha --json";
    let mut c = Cli {
        args: args(command)?,
        state: State::default(),
        path: dir.path().join("session.json"),
        channel: tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
    };
    c.state.select_project("workspace", "project");
    let review = proposal();
    let mut changed = review.clone();
    changed.bot_login.clear();
    changed.bot_user_id = 0;
    let blocked = authorize(&c, &changed, false)?.unwrap_or_default();
    assert_eq!(blocked["review"]["bot_user_id"], 0);
    assert_eq!(blocked["review"]["publication_allowed"], false);
    assert!(blocked.get("approvalDigest").is_none());
    assert!(authorize(&c, &changed, true).is_err());
    let value = authorize(&c, &review, true)?.unwrap_or_default();
    assert_eq!(value["review"]["policy_unchanged"], true);
    assert_eq!(value["review"]["provider_repository_id"], 7);
    assert_eq!(value["review"]["source"]["baseBranch"], "alpha");
    assert!(!c.path.exists());
    let token = value["approvalDigest"].as_str().unwrap_or_default();
    c.args = args(&format!("{command} --approve {token}"))?;
    assert!(authorize(&c, &review, true)?.is_none());
    assert!(authorize(&c, &review, false).is_err());
    changed.clone_from(&review);
    changed.bot_user_id += 1;
    assert!(authorize(&c, &changed, true).is_err());
    changed.clone_from(&review);
    changed.proposed_lock_digest = hash("replaced");
    assert!(authorize(&c, &changed, true).is_err());
    let request = Open {
        review: Some(review),
    };
    c.begin(METHOD, &request)?;
    c.state = State::load(&c.path)?;
    c.args = args("resume --json")?;
    c.state.prepare(&mut c.args)?;
    assert_eq!(c.args.cmd, ACTION);
    assert_eq!(c.pending::<Open>(METHOD)?.as_ref(), Some(&request));
    let replaced = Open {
        review: Some(changed),
    };
    assert!(c.begin(METHOD, &replaced).is_err());
    c.args = args(&format!("{command} --approve stale"))?;
    assert_eq!(
        execute(&mut c, "team/tool").await.err().map(|e| e.code),
        Some(4)
    );
    c.state.select_project("workspace", "other");
    assert_eq!(
        publish(&mut c, &request).await.err().map(|e| e.code),
        Some(4)
    );
    Ok(())
}

#[test]
fn recovered_pull_request_must_belong_to_the_reviewed_repo_and_branch() -> Result<()> {
    let review = proposal();
    let mut receipt = Receipt {
        url: "https://github.com/team/tool/pull/42".into(),
        branch: review.branch.clone(),
        state: "draft".into(),
        head_sha: "b".repeat(40),
    };
    setup::check_receipt(&review.repository, &review.branch, &receipt)?;
    receipt.state = "closed".into();
    setup::check_receipt(&review.repository, &review.branch, &receipt)?;
    receipt.branch = "other".into();
    assert!(setup::check_receipt(&review.repository, &review.branch, &receipt).is_err());
    receipt.branch.clone_from(&review.branch);
    for url in [
        "https://github.com/team/other/pull/42",
        "https://github.com/team/tool/pull/0",
        "https://github.com/team/tool/pull/42/files",
    ] {
        url.clone_into(&mut receipt.url);
        assert!(setup::check_receipt(&review.repository, &review.branch, &receipt).is_err());
    }
    Ok(())
}
