use super::super::super::{Args, State, render};
use super::*;
use crate::developer::repo::inspect;

const COMMAND: &str = "repo review-builder ayni --base main --json";

fn args(text: &str) -> Result<Args> {
    Args::parse(text.split_whitespace().map(str::to_owned))
}

fn snapshot() -> setup::Snapshot {
    setup::Snapshot {
        target: inspect::Source {
            repository: v1::Repository {
                id: "repo".into(),
                full_name: REPOSITORY.into(),
                provider_repository_id: REPOSITORY_ID,
                ..Default::default()
            },
            revision: 3,
            branch: "main".into(),
            commit: RELEASE_COMMIT.into(),
        },
        request: v1::ReviewRepositoryUpgradeRequest {
            workspace_id: "workspace".into(),
            project_id: "project".into(),
            repository_id: "repo".into(),
            inspection_id: "inspection".into(),
            expected_connection_revision: 3,
            base_branch: "main".into(),
            expected_commit_sha: RELEASE_COMMIT.into(),
        },
        input: v1::RepositoryInspectionResult {
            ayni_version: ADMITTED_AYNI_VERSION.into(),
            lock_digest: sha256_fingerprint("lock"),
            ..Default::default()
        },
    }
}

fn proposal() -> BuilderSigning {
    BuilderSigning {
        source: Some(snapshot().request),
        repository: REPOSITORY.into(),
        provider_repository_id: REPOSITORY_ID,
        branch: "ci/manual-signing".into(),
        title: TITLE.into(),
        bot_login: "team-app[bot]".into(),
        bot_user_id: 17,
        path: PATH.into(),
        workflow: WORKFLOW.into(),
        workflow_digest: sha256_fingerprint(WORKFLOW),
        executor_image: EXECUTOR_IMAGE.into(),
        release_version: ADMITTED_AYNI_VERSION.into(),
        release_commit: RELEASE_COMMIT.into(),
    }
}

#[test]
fn only_the_inspected_release_and_fixed_workflow_are_reviewable() -> Result<()> {
    let mut selected = snapshot();
    check_target(&selected)?;
    let mut review = proposal();
    check_proposal(&review)?;
    selected.target.repository.provider_repository_id += 1;
    assert!(check_target(&selected).is_err());
    selected = snapshot();
    selected.input.ayni_version = "0.17.1".into();
    assert!(check_target(&selected).is_err());
    selected = snapshot();
    selected.request.expected_commit_sha = "b".repeat(40);
    assert!(check_target(&selected).is_err());
    assert!(
        selected
            .check(
                review.source.as_ref(),
                &review.repository,
                review.provider_repository_id,
                &review.branch
            )
            .is_err()
    );
    review.workflow.push_str("\non: push\n");
    review.workflow_digest = sha256_fingerprint(&review.workflow);
    assert!(check_proposal(&review).is_err());
    for changed in [
        BuilderSigning {
            path: ".github/workflows/other.yml".into(),
            ..proposal()
        },
        BuilderSigning {
            workflow_digest: sha256_fingerprint("wrong"),
            ..proposal()
        },
        BuilderSigning {
            executor_image: "other".into(),
            ..proposal()
        },
        BuilderSigning {
            source: None,
            ..proposal()
        },
    ] {
        assert!(check_proposal(&changed).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn full_diff_is_visible_even_without_publication_permission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut c = Cli {
        args: args(COMMAND)?,
        state: State::default(),
        path: dir.path().join("session.json"),
        channel: tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
    };
    c.state.select_project("workspace", "project");
    let review = proposal();
    for allowed in [false, true] {
        let value = authorize(&c, &review, allowed)?.unwrap_or_default();
        assert_eq!(value["review"]["workflow"], WORKFLOW);
        assert_eq!(
            value["review"]["workflow_digest"],
            sha256_fingerprint(WORKFLOW)
        );
        assert_eq!(
            value["review"]["required_permissions"]["workflows"],
            "write"
        );
        assert_eq!(value["approvalRequired"], allowed);
        assert_eq!(value["approvalDigest"].is_string(), allowed);
        let mut bytes = Vec::new();
        assert!(render::display(&mut bytes, &value)?);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(&format!("--- /dev/null\n+++ b/{PATH}\n")));
        assert!(text.contains(&workflow_diff()));
        assert_eq!(text.contains("--approve "), allowed);
        let added: String = workflow_diff()
            .split_inclusive('\n')
            .skip(5)
            .filter_map(|line| line.strip_prefix('+'))
            .collect();
        assert_eq!(added, WORKFLOW);
    }
    assert!(!c.path.exists());
    let value = authorize(&c, &review, true)?.unwrap_or_default();
    let token = value["approvalDigest"].as_str().unwrap_or_default();
    c.args = args(&format!("{COMMAND} --approve {token}"))?;
    assert!(authorize(&c, &review, true)?.is_none());
    assert!(authorize(&c, &review, false).is_err());
    let mut changed = review.clone();
    changed.bot_user_id += 1;
    assert!(authorize(&c, &changed, true).is_err());
    changed.clone_from(&review);
    changed.branch = "ci/other".into();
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
    c.args = args(&format!("{COMMAND} --approve stale"))?;
    assert_eq!(execute(&mut c, "ayni").await.err().map(|e| e.code), Some(4));
    Ok(())
}
