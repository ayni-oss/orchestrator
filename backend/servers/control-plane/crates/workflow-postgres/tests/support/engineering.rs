//! Exercise the real `PostgreSQL` handoff between the coding, verification,
//! cleanup, repair and publication authorities using the scripted provider.
use super::{
    ExecutionInputs, Fixture, PlanContent, PlanTaskSpecification, REPOSITORY, Result, StoreError,
    TaskOutcome, TaskSupervisor, TaskWorker, WorkflowStore, digest, fixture, key, quality,
};
use ayni_orchestrator_events::task_execution::{
    BehaviorProbe, EngineeringGrant, ProbeResult, TaskCommand,
};
use ayni_orchestrator_workflow_postgres::{
    plans::TaskExecutionAllowance, store::engineering::Decision,
};

pub fn specification(repository: &str, manual: bool, rounds: u32) -> PlanTaskSpecification {
    let read = vec!["src/main.rs".into()];
    let grant = EngineeringGrant {
        read: read.clone(),
        edit: read.clone(),
        commands: vec!["cargo-test".into()],
        max_rounds: rounds,
        checks: vec![BehaviorProbe {
            id: "rounded".into(),
            bin: "sandbox".into(),
            args: vec!["2.5".into()],
            expected_stdout: "3\n".into(),
            expect_success: true,
        }],
        ..Default::default()
    };
    let mut spec = PlanTaskSpecification {
        key: "rounding".into(),
        objective: "Fix rounding".into(),
        scope: "Round half up".into(),
        repository: repository.into(),
        source_ref: "refs/heads/alpha".into(),
        source_paths: read,
        acceptance_criteria: vec!["Round 2.5 to 3".into()],
        allowance: Some(TaskExecutionAllowance {
            max_seconds: 600,
            max_tokens: 10_000,
        }),
        engineering: Some(grant),
        ..Default::default()
    };
    if manual {
        spec.judgment_ids.push("readability".into());
        spec.acceptance_criteria
            .push("The rounding rule is clearly named".into());
    }
    spec
}

async fn start(repository: &str, manual: bool, rounds: u32) -> Result<Fixture> {
    let mut f = Box::pin(fixture(0, None, repository)).await?;
    let content = PlanContent {
        title: "Reviewed behavior".into(),
        objective: "Check and repair rounding".into(),
        scope: "Selected source only".into(),
        tasks: vec![specification(repository, manual, rounds)],
        ..Default::default()
    };
    let version = f
        .store
        .create_plan(f.scope(), &key(), "", &content)
        .await?
        .version;
    let approval = f
        .store
        .approve_plan(
            f.scope(),
            &key(),
            &version.plan_id,
            &version.id,
            &version.content_digest,
        )
        .await?;
    let task = &approval.tasks[0].id;
    let inputs = ExecutionInputs {
        repository: repository.into(),
        source_ref: "refs/heads/alpha".into(),
        source_commit: "a".repeat(40),
        lock_digest: digest(b"lock"),
        runtime_image: format!("example/runtime@{}", digest(b"image")),
        max_seconds: 600,
        max_tokens: 10_000,
        upstream_selections: vec![],
    };
    let prepared = f
        .store
        .prepare_task_execution(f.scope(), &key(), task, &inputs)
        .await?;
    f.store
        .start_task_execution(
            f.scope(),
            task,
            &prepared.attempt_id,
            &key(),
            b"fixture-pack",
        )
        .await?;
    f.attempts.push(prepared);
    Ok(f)
}

pub fn probes(passing: bool) -> Vec<ProbeResult> {
    vec![
        ProbeResult::evaluate("cargo-test", Some(0), &digest(b"ok"), None),
        ProbeResult {
            id: "rounded".into(),
            exit_code: Some(0),
            state: if passing { "passed" } else { "failed" }.into(),
            stdout_digest: digest(if passing { b"3\n" } else { b"2\n" }),
        },
    ]
}

async fn send_checks(f: &Fixture, attempt: &str, uid: &str, passing: bool) -> Result {
    let mut wrong = probes(false);
    wrong[1].state = "passed".into();
    let mut reordered = probes(true);
    reordered.reverse();
    for results in [wrong, reordered, vec![]] {
        assert!(matches!(
            f.store
                .task_worker(attempt, 1, uid, &TaskWorker::ProbeReport { results })
                .await,
            Err(StoreError::InvalidInput("probe_results"))
        ));
    }
    let report = TaskWorker::ProbeReport {
        results: probes(passing),
    };
    for _ in 0..2 {
        assert!(
            f.store
                .task_worker(attempt, 1, uid, &report)
                .await?
                .authorized
        );
    }
    assert!(matches!(
        f.store
            .task_worker(
                attempt,
                1,
                uid,
                &TaskWorker::ProbeReport {
                    results: probes(!passing)
                }
            )
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    Ok(())
}

async fn finish(f: &Fixture, attempt: &str, passing: bool) -> Result<TaskCommand> {
    let run = f
        .store
        .task_supervisor(&TaskSupervisor::Poll)
        .await?
        .ok_or("claim missing")?;
    assert_eq!(run.command.attempt_id, attempt);
    let uid = key();
    f.store
        .task_supervisor(&TaskSupervisor::Observe {
            attempt_id: attempt.into(),
            generation: 1,
            pod_uid: uid.clone(),
        })
        .await?;
    let value = if passing { 3 } else { 2 };
    let outcome = TaskOutcome {
        state: "completed".into(),
        total_tokens: Some(120),
        patch: format!(
            "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-const N: u32 = 0;\n+const N: u32 = {value};\n"
        ),
        ..Default::default()
    };
    f.store
        .task_worker(
            attempt,
            1,
            &uid,
            &TaskWorker::Report {
                outcome: outcome.clone(),
            },
        )
        .await?;
    let premature = TaskWorker::ProbeReport {
        results: probes(true),
    };
    assert!(matches!(
        f.store.task_worker(attempt, 1, &uid, &premature).await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let managed = quality(&run.command, &outcome, true);
    f.store
        .task_worker(
            attempt,
            1,
            &uid,
            &TaskWorker::QualityReport { outcome: managed },
        )
        .await?;
    send_checks(f, attempt, &uid, passing).await?;
    let before = f
        .store
        .candidate_evidence(f.scope(), &run.command.task_id, attempt)
        .await?;
    assert!(!before.accepted);
    let stop = TaskSupervisor::Stopped {
        attempt_id: attempt.into(),
        generation: 1,
        pod_uid: uid,
    };
    // Cleanup replay must never enqueue two children.
    for _ in 0..2 {
        f.store.task_supervisor(&stop).await?;
    }
    Ok(run.command)
}

pub async fn verified(repository: &str) -> Result<Fixture> {
    let f = start(repository, false, 1).await?;
    let a = &f.attempts[0];
    finish(&f, &a.attempt_id, true).await?;
    assert!(
        f.store
            .candidate_evidence(f.scope(), &a.task_id, &a.attempt_id)
            .await?
            .accepted
    );
    Ok(f)
}

async fn steps(f: &Fixture, task: &str, attempt: &str) -> Result {
    let mut after = 0;
    let mut history = Vec::new();
    loop {
        let (page, next) = f
            .store
            .task_steps(f.scope(), task, attempt, after, 2)
            .await?;
        assert!((1..=2).contains(&page.len()));
        for step in page {
            assert_eq!(step.sequence as usize, history.len() + 1);
            if step.kind == "check" {
                assert_eq!(step.state, "failed");
            }
            history.push(step.kind);
        }
        if next == 0 {
            break;
        }
        assert!(next > after && next <= 7);
        after = next;
    }
    assert_eq!(
        history,
        [
            "grant",
            "model",
            "tool",
            "checkpoint",
            "quality",
            "command",
            "check",
            "cleanup"
        ]
    );
    assert!(matches!(
        f.store.task_steps(f.scope(), task, attempt, 0, 65).await,
        Err(StoreError::InvalidInput("limit"))
    ));
    Ok(())
}

async fn judge(f: &Fixture, task: &str, attempt: &str, stale: &str) -> Result {
    let ev = f.store.candidate_evidence(f.scope(), task, attempt).await?;
    assert_eq!(ev.checks, probes(true));
    assert_ne!(ev.candidate, stale);
    assert_eq!(ev.pending, ["readability"]);
    assert!(!ev.accepted);
    assert!(matches!(
        f.store
            .review_task_publication(f.scope(), task, attempt)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let k = key();
    let decision = |digest, id, approved| Decision {
        digest,
        id,
        approved,
        reason: "The code names the rounding rule explicitly",
        key: &k,
    };
    for rejected in [
        decision(stale, "readability", true),
        decision(&ev.candidate, "rounded", true),
    ] {
        assert!(matches!(
            f.store
                .decide_candidate(f.scope(), task, attempt, rejected)
                .await,
            Err(StoreError::TaskExecutionConflict)
        ));
    }
    for _ in 0..2 {
        f.store
            .decide_candidate(
                f.scope(),
                task,
                attempt,
                decision(&ev.candidate, "readability", true),
            )
            .await?;
    }
    assert!(matches!(
        f.store
            .decide_candidate(
                f.scope(),
                task,
                attempt,
                decision(&ev.candidate, "readability", false)
            )
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let reopened = WorkflowStore::new(f.runtime.clone());
    let accepted = reopened
        .candidate_evidence(f.scope(), task, attempt)
        .await?;
    assert!(accepted.accepted && accepted.pending.is_empty());
    assert_eq!(accepted.decisions.len(), 1);
    assert!(accepted.acceptance.starts_with("sha256:"));
    let preview = reopened
        .review_task_publication(f.scope(), task, attempt)
        .await?;
    assert!(preview.command.body.contains(&accepted.acceptance));
    assert_eq!(preview.command.quality_digest, accepted.quality);
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with separate runtime role"]
async fn failed_behavior_is_retained_and_only_the_reviewed_repair_can_publish() -> Result {
    let f = start(REPOSITORY, true, 2).await?;
    let first = &f.attempts[0];
    let task = &first.task_id;
    let parent = &first.attempt_id;
    let command = finish(&f, parent, false).await?;
    let old = f.store.candidate_evidence(f.scope(), task, parent).await?;
    assert!(!old.accepted && old.acceptance.is_empty());
    assert_eq!(old.checks, probes(false));
    steps(&f, task, parent).await?;
    let records = f
        .store
        .list_task_recovery(f.scope(), task, parent, "", 10)
        .await?;
    assert_eq!(records.records.len(), 1);
    assert_eq!(records.confirmations.len(), 1);
    let child = &records.confirmations[0].attempt_id;
    assert_ne!(parent, child);
    let feedback = f
        .store
        .list_task_feedback(&f.workspace, &f.project, &f.conversation, "", 10)
        .await?;
    assert_eq!(feedback.feedback.len(), 1);
    assert_eq!(feedback.feedback[0].safe_reason, "behavior_failed");
    assert_eq!(feedback.feedback[0].recovery_attempt_id, *child);
    let repaired = finish(&f, child, true).await?;
    assert_eq!(repaired.engineering, command.engineering);
    assert_eq!(repaired.max_tokens, command.max_tokens - 120);
    assert!(repaired.max_seconds <= command.max_seconds);
    let link = repaired.recovery.as_ref().ok_or("repair lost parent")?;
    assert_eq!(link.parent_attempt_id, *parent);
    assert_eq!(link.proposal_digest, records.records[0].content_digest);
    judge(&f, task, child, &old.candidate).await?;
    let reopened = WorkflowStore::new(f.runtime.clone());
    let failed = reopened.get_task_run(f.scope(), task, parent).await?;
    assert_eq!(failed.quality.ok_or("quality")?.state, "passed");
    assert_eq!(failed.outcome.ok_or("patch")?.patch, link.seed_patch);
    let retained = reopened.candidate_evidence(f.scope(), task, parent).await?;
    assert_eq!(retained.candidate, old.candidate);
    assert_eq!(retained.checks, old.checks);
    assert!(!retained.accepted);
    assert!(
        reopened
            .review_task_publication(f.scope(), task, parent)
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with separate runtime role"]
async fn passing_quality_cannot_publish_failed_behavior_after_round_exhaustion() -> Result {
    let f = start(REPOSITORY, false, 1).await?;
    let a = &f.attempts[0];
    let task = &a.task_id;
    let attempt = &a.attempt_id;
    finish(&f, attempt, false).await?;
    let run = f.store.get_task_run(f.scope(), task, attempt).await?;
    let managed = run.quality.ok_or("quality missing")?;
    assert_eq!(managed.state, "passed");
    let patch = digest(run.outcome.ok_or("patch missing")?.patch.as_bytes());
    let evidence = f.store.candidate_evidence(f.scope(), task, attempt).await?;
    assert!(evidence.pending.is_empty() && !evidence.accepted);
    assert!(
        f.store
            .list_task_recovery(f.scope(), task, attempt, "", 10)
            .await?
            .confirmations
            .is_empty()
    );
    assert!(matches!(
        f.store
            .review_task_publication(f.scope(), task, attempt)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    assert!(matches!(
        f.store
            .start_task_publication(f.scope(), task, attempt, &key(), &patch, &evidence.quality)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    assert!(
        f.store
            .get_task_publication(f.scope(), task, attempt)
            .await?
            .is_none()
    );
    Ok(())
}
