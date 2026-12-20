//! Worker and forge callbacks for the isolated publication scenario.
use super::{PR_NUMBER, PR_URL, REPOSITORY, TestResult, key};
use ayni_orchestrator_api::v1::GetTaskAttemptRequest;
use ayni_orchestrator_events::{
    task_execution::{
        ProbeResult, SupervisorRequest as TaskSupervisor, TaskCommand, TaskOutcome,
        WorkerRequest as TaskWorker, digest,
    },
    task_publication::{PublicationOutcome, PublicationRun, PublicationWorkerRequest},
    task_quality::{QualityOutcome, snapshot_digest},
};
use ayni_orchestrator_workflow_postgres::{StoreError, WorkflowStore};

pub(super) async fn complete_task(
    store: &WorkflowStore,
    attempt: &GetTaskAttemptRequest,
    added_line: &str,
) -> TestResult {
    let run = store
        .task_supervisor(&TaskSupervisor::Poll)
        .await?
        .ok_or("coding work missing")?;
    assert_eq!(run.command.attempt_id, attempt.attempt_id);
    let pod_uid = key();
    let generation = run.generation;
    store
        .task_supervisor(&TaskSupervisor::Observe {
            attempt_id: attempt.attempt_id.clone(),
            generation,
            pod_uid: pod_uid.clone(),
        })
        .await?;
    let outcome = TaskOutcome {
        state: "completed".into(),
        patch: format!(
            "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1,2 @@\n # README\n+{added_line}\n"
        ),
        ..Default::default()
    };
    for report in [
        TaskWorker::Report {
            outcome: outcome.clone(),
        },
        TaskWorker::QualityReport {
            outcome: quality(&run.command, &outcome),
        },
        TaskWorker::ProbeReport {
            results: vec![ProbeResult {
                id: "example".into(),
                state: "passed".into(),
                exit_code: Some(0),
                stdout_digest: digest(b"ok\n"),
            }],
        },
    ] {
        store
            .task_worker(&attempt.attempt_id, generation, &pod_uid, &report)
            .await?;
    }
    store
        .task_supervisor(&TaskSupervisor::Stopped {
            attempt_id: attempt.attempt_id.clone(),
            generation,
            pod_uid,
        })
        .await?;
    Ok(())
}

fn quality(command: &TaskCommand, coding: &TaskOutcome) -> QualityOutcome {
    let hash = digest(b"fixture managed evidence");
    let artifact = serde_json::json!({
        "schema_version": "0.5.0",
        "invocation": {"command": "check", "scope": {}},
        "execution_mode": "managed",
        "environment_lock_fingerprint": hash,
        "source_fingerprint": hash,
        "contract_digest": hash,
        "prebuilt_runtime": {"metadata_digest": hash, "certificate": {"certificate": {"platform": "linux/arm64", "lock_fingerprint": hash}}},
        "tool_versions": [{"tool": "rust", "version": "1.94.0"}],
        "completion": {"scope": "repository", "state": "complete", "expected_targets": 1, "completed_targets": 1, "detected_targets": 1, "skipped_targets": 0, "issues": []},
        "aggregate": {"status": "pass", "total_rows": 1, "passing_rows": 1, "failing_rows": 0},
        "rows": [{"pass": true}]
    }).to_string();
    QualityOutcome {
        state: "passed".into(),
        snapshot_digest: snapshot_digest(command, coding),
        validation_input_digest: hash.clone(),
        lock_digest: command.lock_digest.clone(),
        runtime_image: command.runtime_image.clone(),
        runtime_platform: "linux/arm64".into(),
        runtime_metadata_digest: hash.clone(),
        executor_digest: hash.clone(),
        contract_digest: hash.clone(),
        lock_fingerprint: hash.clone(),
        source_fingerprint: hash,
        exit_code: Some(0),
        artifact_digest: digest(artifact.as_bytes()),
        artifact,
        expected_targets: 1,
        completed_targets: 1,
        ..Default::default()
    }
}

pub(super) async fn report_publication(
    store: &WorkflowStore,
    run: &PublicationRun,
    pod_uid: &str,
    new_head: &str,
) -> TestResult {
    let worker = async |step: PublicationWorkerRequest| {
        store
            .publication_worker(
                (&run.command.workspace_id, REPOSITORY),
                &run.command.publication_id,
                run.generation,
                pod_uid,
                &step,
            )
            .await
    };
    for step in [
        PublicationWorkerRequest::Prepared {
            commit_sha: new_head.into(),
            tree_sha: "d".repeat(40),
        },
        PublicationWorkerRequest::BeginCreate,
    ] {
        assert!(worker(step).await?.authorized);
    }
    let outcome = PublicationOutcome {
        state: "draft".into(),
        commit_sha: new_head.into(),
        pr_number: PR_NUMBER,
        pr_url: PR_URL.into(),
        pr_state: "draft".into(),
        ..Default::default()
    };
    if run.command.revision_target.is_some() {
        let wrong_pr = PublicationOutcome {
            pr_number: PR_NUMBER + 1,
            pr_url: "https://github.com/fixture/reviewed-publication/pull/8".into(),
            ..outcome.clone()
        };
        assert!(matches!(
            worker(PublicationWorkerRequest::Report { outcome: wrong_pr }).await,
            Err(StoreError::InvalidInput("publication_outcome"))
        ));
    }
    assert!(
        worker(PublicationWorkerRequest::Report { outcome })
            .await?
            .authorized
    );
    Ok(())
}
