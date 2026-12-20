use super::{
    Result, plan_preview,
    request::{Target, draft, revision},
    run_preview, v1,
};
use ayni_orchestrator_events::plan_proposals::TaskExecutionAllowance;

const LIMITS: TaskExecutionAllowance = TaskExecutionAllowance {
    max_seconds: 900,
    max_tokens: 32_000,
};
const REPO: &str = "https://github.com/example/project.git";

fn target() -> Target {
    Target {
        repository: REPO.into(),
        source_ref: "refs/heads/alpha".into(),
        follows: String::new(),
        files: Vec::new(),
    }
}

#[test]
fn operator_draft_binds_exact_files_criteria_branch_and_limits() -> Result<()> {
    let objective = format!("{}\nPreserve the previous response.", "é".repeat(200));
    let files = vec!["src/main.rs".into(), "tests/usage.rs".into()];
    let criteria = vec!["Help prints usage.".into(), "Help exits with 0.".into()];
    let (plan, follows) = draft(
        &objective,
        target(),
        files.clone(),
        criteria.clone(),
        LIMITS,
    )?;
    assert!(follows.is_empty());
    assert_eq!(plan.title, "é".repeat(128));
    assert_eq!(plan.objective, objective);
    assert_eq!(plan.tasks.len(), 1);
    let task = &plan.tasks[0];
    assert_eq!(task.repository, REPO);
    assert_eq!(task.source_ref, "refs/heads/alpha");
    assert_eq!(task.source_paths, files);
    assert_eq!(task.acceptance_criteria, criteria);
    assert_eq!(
        task.allowance,
        Some(v1::TaskExecutionAllowance {
            max_seconds: 900,
            max_tokens: 32_000
        })
    );
    Ok(())
}

#[test]
fn request_normalizes_branch_names_and_reserves_task_branches_for_continuation() -> Result<()> {
    assert_eq!(super::request::source_ref("alpha")?, "refs/heads/alpha");
    assert_eq!(
        super::request::source_ref("refs/heads/alpha")?,
        "refs/heads/alpha"
    );
    for bad in [
        "refs/heads/task/abc",
        "task/abc",
        "refs/tags/v1",
        "../x",
        "",
    ] {
        assert!(super::request::source_ref(bad).is_err());
    }
    Ok(())
}

#[test]
fn invalid_scopes_and_non_positive_or_excessive_limits_are_rejected() {
    let build = |files, limits| draft("Change one file", target(), files, vec![], limits);
    for paths in [
        vec![],
        vec![".ayni.lock".into()],
        vec!["../secret".into()],
        vec!["a".into(), "a".into()],
    ] {
        assert!(build(paths, LIMITS).is_err());
    }
    for limits in [
        TaskExecutionAllowance {
            max_seconds: 0,
            ..LIMITS
        },
        TaskExecutionAllowance {
            max_tokens: 200_001,
            ..LIMITS
        },
    ] {
        assert!(build(vec!["src/lib.rs".into()], limits).is_err());
    }
}

fn admitted() -> v1::AdmittedTask {
    v1::AdmittedTask {
        id: "task".into(),
        plan_id: "previous-plan".into(),
        specification: Some(v1::PlanTaskSpecification {
            repository: REPO.into(),
            source_ref: "refs/heads/main".into(),
            source_paths: vec!["src/lib.rs".into()],
            allowance: Some(v1::TaskExecutionAllowance {
                max_seconds: 600,
                max_tokens: 8000,
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn publication() -> v1::TaskPublication {
    v1::TaskPublication {
        publication_id: "first".into(),
        attempt_id: "first".into(),
        repository: REPO.into(),
        branch: "task/first".into(),
        pr_number: 32,
        state: "draft".into(),
        pr_state: "open".into(),
        ..Default::default()
    }
}

fn attempt(publication: v1::TaskPublication) -> v1::TaskAttempt {
    v1::TaskAttempt {
        task_id: "task".into(),
        attempt_id: publication.attempt_id.clone(),
        publication: Some(publication),
        ..Default::default()
    }
}

#[test]
fn followup_inherits_files_and_targets_the_original_branch_on_each_revision() -> Result<()> {
    let previous = admitted();
    let first = attempt(publication());
    let (plan, follows) = draft(
        "Fix the example",
        revision(&previous, &first)?,
        vec![],
        vec![],
        LIMITS,
    )?;
    assert_eq!(follows, "previous-plan");
    assert_eq!(plan.tasks[0].source_ref, "refs/heads/task/first");
    assert_eq!(plan.tasks[0].source_paths, ["src/lib.rs"]);
    assert_eq!(plan.tasks[0].acceptance_criteria, ["Fix the example"]);

    let mut second = attempt(v1::TaskPublication {
        publication_id: "second".into(),
        attempt_id: "second".into(),
        ..publication()
    });
    second.revision_target = Some(v1::TaskRevisionTarget {
        publication_id: "first".into(),
        pr_number: 32,
        base_branch: "main".into(),
    });
    let revised = v1::AdmittedTask {
        plan_id: "follow-up".into(),
        specification: Some(plan.tasks[0].clone()),
        ..previous
    };
    let (newer, parent) = draft(
        "Adjust tests",
        revision(&revised, &second)?,
        vec!["tests/test.rs".into()],
        vec![],
        LIMITS,
    )?;
    assert_eq!(parent, "follow-up");
    assert_eq!(newer.tasks[0].source_ref, "refs/heads/task/first");
    assert_eq!(newer.tasks[0].source_paths, ["tests/test.rs"]);
    Ok(())
}

#[test]
fn followup_rejects_closed_unconfirmed_or_redirected_publications() {
    for prior in [
        v1::TaskPublication {
            pr_state: "merged".into(),
            ..publication()
        },
        v1::TaskPublication {
            state: "uncertain".into(),
            ..publication()
        },
        v1::TaskPublication {
            branch: "main".into(),
            ..publication()
        },
        v1::TaskPublication {
            repository: "https://github.com/example/other.git".into(),
            ..publication()
        },
    ] {
        assert!(revision(&admitted(), &attempt(prior)).is_err());
    }
}

#[test]
fn plan_preview_checks_the_reviewed_version_and_keeps_run_blockers_separate() -> Result<()> {
    let version = v1::PlanVersion {
        plan_id: "plan".into(),
        id: "v1".into(),
        content_digest: "digest".into(),
        content: Some(v1::PlanContent::default()),
        ..Default::default()
    };
    let mut checked = v1::ValidatePlanVersionResponse {
        plan_id: "plan".into(),
        version_id: "v1".into(),
        content_digest: "digest".into(),
        tasks: vec![v1::PlanTaskValidation {
            task_key: "change".into(),
            review_blockers: vec![v1::TaskReviewBlocker::VerifiedRuntimeRequired as i32],
            ..Default::default()
        }],
        ..Default::default()
    };
    let preview = plan_preview(&version, &checked)?;
    assert_eq!(
        preview["validation"]["tasks"][0]["reviewBlockers"][0],
        "TASK_REVIEW_BLOCKER_VERIFIED_RUNTIME_REQUIRED"
    );
    checked.version_id = "v2".into();
    assert!(plan_preview(&version, &checked).is_err());
    checked.version_id = "v1".into();
    checked.content_digest = "changed".into();
    assert!(plan_preview(&version, &checked).is_err());
    Ok(())
}

#[test]
fn preview_binds_commit_lock_runtime_and_refuses_allowance_changes() -> Result<()> {
    let inputs = v1::TaskExecutionInputs {
        repository: REPO.into(),
        source_ref: "refs/heads/main".into(),
        source_commit: "commit".into(),
        lock_digest: "lock".into(),
        runtime_image: "image".into(),
        max_seconds: 600,
        max_tokens: 8000,
        ..Default::default()
    };
    let review = |inputs| v1::ReviewTaskRunResponse {
        inputs: Some(inputs),
        ..Default::default()
    };
    let config = v1::AgentConfiguration {
        max_input_tokens: 8192,
        max_output_tokens: 2048,
        instructions: "private project instructions".into(),
        ..Default::default()
    };
    let preview = run_preview(&admitted(), &review(inputs.clone()), &config)?;
    assert!(
        preview["project_model"]["warning"]
            .as_str()
            .is_some_and(|s| s.contains("approved task total"))
    );
    assert!(!preview.to_string().contains(&config.instructions));
    assert_eq!(preview["review"]["inputs"]["sourceCommit"], "commit");
    assert_eq!(preview["review"]["inputs"]["lockDigest"], "lock");
    assert_eq!(preview["review"]["inputs"]["runtimeImage"], "image");
    assert!(
        run_preview(
            &admitted(),
            &review(v1::TaskExecutionInputs {
                max_tokens: 8001,
                ..inputs
            }),
            &config
        )
        .is_err()
    );
    Ok(())
}
