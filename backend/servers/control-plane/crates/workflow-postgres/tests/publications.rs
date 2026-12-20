//! Publication review, immutable inputs, action permits and restart fencing.
use ayni_orchestrator_events::{
    task_execution::{
        SupervisorRequest as TaskSupervisor, TaskOutcome, WorkerRequest as TaskWorker, digest,
    },
    task_publication::{
        PublicationOutcome, PublicationSupervisorRequest as Supervisor,
        PublicationWorkerRequest as Worker,
    },
    task_quality::{QualityOutcome, snapshot_digest},
};
use ayni_orchestrator_workflow_postgres::{
    StoreError, WorkflowStore, connect,
    execution::{ExecutionInputs, TaskExecutionPreparation},
    migrate_for_runtime,
    plans::{PlanContent, PlanScope, PlanTaskSpecification},
};
use std::error::Error;
use uuid::Uuid;
#[path = "support/engineering.rs"]
mod engineering;
#[path = "support/publication_membership.rs"]
mod publication_membership;
#[path = "support/source_retention.rs"]
mod source_retention;
type Result<T = ()> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const REPOSITORY: &str = "https://github.com/example/publication-fixture.git";
const PATCH: &str = "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-const N: u32 = 0;\n+const N: u32 = 3;\n";
fn key() -> String {
    Uuid::now_v7().to_string()
}
struct Fixture {
    store: WorkflowStore,
    admin: String,
    runtime: String,
    workspace: String,
    project: String,
    conversation: String,
    attempts: Vec<TaskExecutionPreparation>,
    quality: QualityOutcome,
}
impl Fixture {
    fn scope(&self) -> PlanScope<'_> {
        PlanScope {
            workspace: &self.workspace,
            project: &self.project,
            conversation: &self.conversation,
        }
    }
}
#[tokio::test]
#[ignore = "requires disposable PostgreSQL with separate runtime role"]
async fn publication_freezes_reviewed_evidence_and_never_reissues_create_authority() -> Result {
    let f = fixture(4, Some(1), REPOSITORY)
        .await
        .map_err(|e| format!("publication fixture: {e}"))?;
    deny_ineligible_and_rollback(&f)
        .await
        .map_err(|e| format!("publication rollback: {e}"))?;
    let a = &f.attempts[0];
    let patch = digest(PATCH.as_bytes());
    let quality = digest(&serde_json::to_vec(&f.quality)?);
    let request_key = key();
    let receipt = f
        .store
        .start_task_publication(
            f.scope(),
            &a.task_id,
            &a.attempt_id,
            &request_key,
            &patch,
            &quality,
        )
        .await?;
    assert_eq!(receipt.publication_id, a.attempt_id);
    assert_eq!(
        f.store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &request_key,
                &patch,
                &quality
            )
            .await?,
        receipt
    );
    assert!(matches!(
        f.store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &request_key,
                &digest(b"changed"),
                &quality
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    assert!(
        f.store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &key(),
                &patch,
                &quality
            )
            .await
            .is_err()
    );
    let (uid, commit) = claim_and_consume(&f, &receipt.publication_id, &patch, &quality).await?;
    recover_ambiguous_create(&f, &receipt.publication_id, &uid, &commit)
        .await
        .map_err(|e| format!("publication recovery: {e}"))?;
    source_retention::prove(&f, &receipt.publication_id, &request_key, &patch, &quality).await?;
    cancel_and_expire(&f)
        .await
        .map_err(|e| format!("publication cancellation/expiry: {e}"))?;
    maximum_upstream_selections_are_exact_and_survive_restart(
        &fixture(31, None, REPOSITORY).await?,
    )
    .await?;
    publication_membership::prove().await?;
    println!(
        "publication-authority: reviewed-quality=pass immutable-inputs=pass receipt-retry=pass rollback=pass consumed-create-permit=pass lease-fence=pass uncertain-recovery=pass cancellation=pass expiry=pass"
    );
    Ok(())
}
async fn fixture(
    upstream_count: usize,
    failing_task: Option<usize>,
    repository: &str,
) -> Result<Fixture> {
    fixture_for_task(
        upstream_count,
        failing_task,
        &engineering::specification(repository, false, 1),
    )
    .await
}

async fn fixture_for_task(
    upstream_count: usize,
    failing_task: Option<usize>,
    spec: &PlanTaskSpecification,
) -> Result<Fixture> {
    let repository = spec.repository.as_str();
    let admin = std::env::var("AYNI_POSTGRES_FEASIBILITY_URL")?;
    let runtime = std::env::var("AYNI_POSTGRES_RUNTIME_FEASIBILITY_URL")?;
    migrate_for_runtime(
        &admin,
        &std::env::var("AYNI_POSTGRES_RUNTIME_FEASIBILITY_ROLE")?,
    )
    .await?;
    let store = WorkflowStore::new(runtime.clone());
    let workspace = store
        .create_workspace(&key(), "Publication")
        .await?
        .resource
        .id;
    let project = store
        .create_project(&key(), &workspace, "Publication", "Drafts")
        .await?
        .resource
        .id;
    let conversation = store
        .create_conversation(&key(), &workspace, &project, "Origin")
        .await?
        .resource
        .id;
    let scope = PlanScope {
        workspace: &workspace,
        project: &project,
        conversation: &conversation,
    };
    let content = PlanContent {
        title: "Reviewable changes".into(),
        objective: "Publish reviewed changes".into(),
        scope: "Only selected repository".into(),
        tasks: (0..=upstream_count)
            .map(|n| PlanTaskSpecification {
                key: format!("task{n}"),
                objective: "Improve the fixture".into(),
                depends_on: if n == upstream_count {
                    (0..n).map(|i| format!("task{i}")).collect()
                } else {
                    vec![]
                },
                ..spec.clone()
            })
            .collect(),
        ..Default::default()
    };
    let version = store
        .create_plan(scope, &key(), "", &content)
        .await?
        .version;
    let approved = store
        .approve_plan(
            scope,
            &key(),
            &version.plan_id,
            &version.id,
            &version.content_digest,
        )
        .await?;
    let inputs = ExecutionInputs {
        repository: repository.into(),
        source_ref: "refs/heads/alpha".into(),
        source_commit: "a".repeat(40),
        lock_digest: digest(b"lock"),
        runtime_image: format!("example/runtime@{}", digest(b"image")),
        max_seconds: 600,
        max_tokens: 10000,
        upstream_selections: vec![],
    };
    let mut attempts = Vec::new();
    let mut quality = QualityOutcome::default();
    for (n, task) in approved.tasks.iter().take(upstream_count).enumerate() {
        let a = store
            .prepare_task_execution(scope, &key(), &task.id, &inputs)
            .await?;
        let q = complete(&store, scope, &a, Some(n) != failing_task)
            .await
            .map_err(|e| format!("fixture coding {n}: {e}"))?;
        if n == 0 {
            quality = q;
        }
        attempts.push(a);
    }
    Ok(Fixture {
        store,
        admin,
        runtime,
        workspace,
        project,
        conversation,
        attempts,
        quality,
    })
}
async fn complete(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    a: &TaskExecutionPreparation,
    passing: bool,
) -> Result<QualityOutcome> {
    store
        .start_task_execution(scope, &a.task_id, &a.attempt_id, &key(), b"fixture-pack")
        .await?;
    let run = store
        .task_supervisor(&TaskSupervisor::Poll)
        .await?
        .ok_or("coding claim")?;
    let uid = key();
    store
        .task_supervisor(&TaskSupervisor::Observe {
            attempt_id: a.attempt_id.clone(),
            generation: 1,
            pod_uid: uid.clone(),
        })
        .await?;
    let outcome = TaskOutcome {
        state: "completed".into(),
        patch: PATCH.into(),
        ..Default::default()
    };
    store
        .task_worker(
            &a.attempt_id,
            1,
            &uid,
            &TaskWorker::Report {
                outcome: outcome.clone(),
            },
        )
        .await?;
    let quality = quality(&run.command, &outcome, passing);
    assert!(quality.validate());
    store
        .task_worker(
            &a.attempt_id,
            1,
            &uid,
            &TaskWorker::QualityReport {
                outcome: quality.clone(),
            },
        )
        .await?;
    if passing && run.command.engineering.is_some() {
        store
            .task_worker(
                &a.attempt_id,
                1,
                &uid,
                &TaskWorker::ProbeReport {
                    results: engineering::probes(true),
                },
            )
            .await?;
    }
    store
        .task_supervisor(&TaskSupervisor::Stopped {
            attempt_id: a.attempt_id.clone(),
            generation: 1,
            pod_uid: uid,
        })
        .await?;
    Ok(quality)
}
fn quality(
    command: &ayni_orchestrator_events::task_execution::TaskCommand,
    coding: &TaskOutcome,
    passing: bool,
) -> QualityOutcome {
    let hash = digest(b"evidence");
    let artifact=serde_json::json!({"schema_version":"0.5.0","invocation":{"command":"check","scope":{}},"execution_mode":"managed","environment_lock_fingerprint":hash,"source_fingerprint":hash,"contract_digest":hash,"prebuilt_runtime":{"metadata_digest":hash,"certificate":{"certificate":{"platform":"linux/arm64","lock_fingerprint":hash}}},"tool_versions":[{"tool":"rust","version":"1.94.0"}],"completion":{"scope":"repository","state":"complete","expected_targets":1,"completed_targets":1,"detected_targets":1,"skipped_targets":0,"issues":[]},"aggregate":{"status":if passing{"pass"}else{"fail"},"total_rows":1,"passing_rows":u64::from(passing),"failing_rows":u64::from(!passing)},"rows":[{"pass":passing}]}).to_string();
    QualityOutcome {
        state: if passing { "passed" } else { "failed" }.into(),
        safe_reason: if passing { "" } else { "quality_failed" }.into(),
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
        exit_code: Some(i32::from(!passing)),
        artifact_digest: digest(artifact.as_bytes()),
        artifact,
        expected_targets: 1,
        completed_targets: 1,
    }
}
#[tokio::test]
#[ignore = "requires disposable PostgreSQL with separate runtime role"]
async fn scripted_quality_only_run_cannot_authorize_publication() -> Result {
    let mut legacy = engineering::specification(REPOSITORY, false, 1);
    legacy.engineering = None;
    let f = fixture_for_task(1, None, &legacy).await?;
    let a = &f.attempts[0];
    assert_eq!(f.quality.state, "passed");
    let patch = digest(PATCH.as_bytes());
    let quality = digest(&serde_json::to_vec(&f.quality)?);
    let task = &a.task_id;
    let attempt = &a.attempt_id;
    assert!(matches!(
        f.store
            .review_task_publication(f.scope(), task, attempt)
            .await,
        Err(StoreError::InvalidInput("independent_checks_required"))
    ));
    assert!(matches!(
        f.store
            .start_task_publication(f.scope(), task, attempt, &key(), &patch, &quality)
            .await,
        Err(StoreError::InvalidInput("independent_checks_required"))
    ));
    assert!(
        f.store
            .get_task_publication(f.scope(), task, attempt)
            .await?
            .is_none()
    );
    Ok(())
}

async fn deny_ineligible_and_rollback(f: &Fixture) -> Result {
    let a = &f.attempts[0];
    let bad = &f.attempts[1];
    let patch = digest(PATCH.as_bytes());
    let quality = digest(&serde_json::to_vec(&f.quality)?);
    assert!(
        f.store
            .start_task_publication(
                f.scope(),
                &bad.task_id,
                &bad.attempt_id,
                &key(),
                &patch,
                &quality
            )
            .await
            .is_err()
    );
    assert!(
        f.store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &key(),
                &digest(b"changed"),
                &quality
            )
            .await
            .is_err()
    );
    assert!(
        f.store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &key(),
                &patch,
                &digest(b"changed")
            )
            .await
            .is_err()
    );
    let wrong = PlanScope {
        conversation: &f.project,
        ..f.scope()
    };
    assert!(
        f.store
            .start_task_publication(wrong, &a.task_id, &a.attempt_id, &key(), &patch, &quality)
            .await
            .is_err()
    );
    let (db, driver) = connect(&f.admin).await?;
    db.batch_execute("CREATE FUNCTION fixture_reject_publication() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture'; END $$; CREATE TRIGGER fixture_reject_publication BEFORE INSERT ON workflow_task_publication_receipts FOR EACH ROW EXECUTE FUNCTION fixture_reject_publication()").await?;
    let result = f
        .store
        .start_task_publication(
            f.scope(),
            &a.task_id,
            &a.attempt_id,
            &key(),
            &patch,
            &quality,
        )
        .await;
    db.batch_execute("DROP TRIGGER fixture_reject_publication ON workflow_task_publication_receipts; DROP FUNCTION fixture_reject_publication()").await?;
    assert!(matches!(result, Err(StoreError::Database(_))));
    assert!(
        f.store
            .get_task_publication(f.scope(), &a.task_id, &a.attempt_id)
            .await?
            .is_none()
    );
    driver.abort();
    Ok(())
}
async fn reject_inconsistent_completion(
    f: &Fixture,
    id: &str,
    old_uid: &str,
    commit: &str,
) -> Result {
    let blocked = Worker::Report {
        outcome: PublicationOutcome {
            state: "blocked".into(),
            safe_reason: "incorrect_terminal".into(),
            commit_sha: commit.into(),
            ..Default::default()
        },
    };
    assert!(
        f.store
            .publication_worker((&f.workspace, REPOSITORY), id, 1, old_uid, &blocked)
            .await
            .is_err()
    );

    assert!(
        f.store
            .cancel_task_publication(
                f.scope(),
                &f.attempts[0].task_id,
                &f.attempts[0].attempt_id,
                &key()
            )
            .await
            .is_err()
    );
    Ok(())
}

async fn recover_ambiguous_create(f: &Fixture, id: &str, old_uid: &str, commit: &str) -> Result {
    reject_inconsistent_completion(f, id, old_uid, commit).await?;
    let (db, driver) = connect(&f.admin).await?;
    let task = f.store.get_task(f.scope(), &f.attempts[0].task_id).await?;
    let before = f.store.get_plan_run(f.scope(), &task.plan_id).await?;
    assert_eq!(before.tasks[0].publication_state, "creating");
    db.execute("UPDATE workflow_task_publications SET lease_until=clock_timestamp()-interval '1 second' WHERE publication_id=$1",&[&id]).await?;
    let uid = key();
    let poll = Supervisor::Poll {
        workspace_id: f.workspace.clone(),
        repository: REPOSITORY.into(),
        pod_uid: uid.clone(),
    };
    let run = f
        .store
        .publication_supervisor(&f.workspace, REPOSITORY, &poll)
        .await?
        .ok_or("recovered claim")?;
    assert_eq!(run.generation, 2);
    assert_eq!(run.state, "uncertain");
    let repeated = Worker::Prepared {
        commit_sha: run.commit_sha,
        tree_sha: run.tree_sha,
    };
    assert!(matches!(
        f.store
            .publication_worker((&f.workspace, REPOSITORY), id, 2, &uid, &repeated)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let after = f.store.get_plan_run(f.scope(), &task.plan_id).await?;
    assert_eq!(after.revision, before.revision + 1);
    assert_ne!(before.cursor, after.cursor);
    assert_eq!(after.tasks[0].publication_state, "uncertain");
    assert!(!after.tasks[0].can_recheck_publication);
    assert!(
        f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                id,
                1,
                old_uid,
                &Worker::BeginCreate
            )
            .await
            .is_err()
    );
    assert!(
        !f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                id,
                2,
                &uid,
                &Worker::BeginCreate
            )
            .await?
            .authorized
    );
    let uncertain = PublicationOutcome {
        state: "uncertain".into(),
        safe_reason: "create_response_lost".into(),
        commit_sha: commit.into(),
        ..Default::default()
    };
    f.store
        .publication_worker(
            (&f.workspace, REPOSITORY),
            id,
            2,
            &uid,
            &Worker::Report { outcome: uncertain },
        )
        .await?;
    let outcome = PublicationOutcome {
        state: "draft".into(),
        commit_sha: commit.into(),
        pr_number: 7,
        pr_url: "https://github.com/example/publication-fixture/pull/7".into(),
        pr_state: "draft".into(),
        ..Default::default()
    };
    let report = Worker::Report {
        outcome: outcome.clone(),
    };
    f.store
        .publication_worker((&f.workspace, REPOSITORY), id, 2, &uid, &report)
        .await?;
    verify_retained_outcome(f, id, &uid, &report, &outcome).await?;
    driver.abort();
    Ok(())
}
async fn cancel_and_expire(f: &Fixture) -> Result {
    let a = &f.attempts[2];
    let run = f
        .store
        .get_task_run(f.scope(), &a.task_id, &a.attempt_id)
        .await?;
    let q = digest(&serde_json::to_vec(&run.quality.ok_or("quality")?)?);
    let patch = digest(PATCH.as_bytes());
    f.store
        .start_task_publication(f.scope(), &a.task_id, &a.attempt_id, &key(), &patch, &q)
        .await?;
    let key = key();
    let cancelled = f
        .store
        .cancel_task_publication(f.scope(), &a.task_id, &a.attempt_id, &key)
        .await?;
    assert_eq!(
        f.store
            .cancel_task_publication(f.scope(), &a.task_id, &a.attempt_id, &key)
            .await?,
        cancelled
    );
    let a = &f.attempts[3];
    let run = f
        .store
        .get_task_run(f.scope(), &a.task_id, &a.attempt_id)
        .await?;
    let q = digest(&serde_json::to_vec(&run.quality.ok_or("quality")?)?);
    f.store
        .start_task_publication(
            f.scope(),
            &a.task_id,
            &a.attempt_id,
            &Uuid::now_v7().to_string(),
            &patch,
            &q,
        )
        .await?;
    let (db, driver) = connect(&f.admin).await?;
    let old: Vec<u8> = db
        .query_one(
            "SELECT command FROM workflow_task_publications WHERE attempt_id=$1",
            &[&a.attempt_id],
        )
        .await?
        .get(0);
    let mut command: ayni_orchestrator_events::task_publication::PublicationCommand =
        serde_json::from_slice(&old)?;
    command.deadline_seconds = 1;
    db.execute(
        "UPDATE workflow_task_publications SET command=$2 WHERE attempt_id=$1",
        &[&a.attempt_id, &serde_json::to_vec(&command)?],
    )
    .await?;
    let poll = Supervisor::Poll {
        workspace_id: f.workspace.clone(),
        repository: REPOSITORY.into(),
        pod_uid: Uuid::now_v7().to_string(),
    };
    assert!(
        f.store
            .publication_supervisor(&f.workspace, REPOSITORY, &poll)
            .await?
            .is_none()
    );
    assert_eq!(
        f.store
            .get_task_publication(f.scope(), &a.task_id, &a.attempt_id)
            .await?
            .ok_or("expired")?
            .state,
        "blocked"
    );
    driver.abort();
    Ok(())
}

async fn claim_and_consume(
    f: &Fixture,
    id: &str,
    patch: &str,
    quality: &str,
) -> Result<(String, String)> {
    let uid = key();
    let poll = Supervisor::Poll {
        workspace_id: f.workspace.clone(),
        repository: REPOSITORY.into(),
        pod_uid: uid.clone(),
    };
    let claimed = f
        .store
        .publication_supervisor(&f.workspace, REPOSITORY, &poll)
        .await?
        .ok_or("claim missing")?;
    assert_eq!(claimed.command.quality_digest, quality);
    assert_eq!(claimed.command.patch_digest, patch);
    assert_eq!(
        claimed.command.branch,
        format!("task/{}", f.attempts[0].attempt_id)
    );
    assert_eq!(claimed.command.base_branch, "alpha");
    assert_eq!(claimed.command.title, "feat(tasks): Improve the fixture");
    assert_eq!(claimed.command.author_name, "Ayni Orchestrator");
    assert_eq!(claimed.command.author_email, "orchestrator@ayni.build");
    assert_eq!(
        claimed.command.commit_message,
        "feat(tasks): Improve the fixture\n\nSigned-off-by: Ayni Orchestrator <orchestrator@ayni.build>\nai-generated: true\n"
    );
    assert!(claimed.command.body.contains("Round 2.5 to 3"));
    assert!(
        claimed
            .command
            .body
            .contains("Independent acceptance: `sha256:")
    );
    assert!(claimed.command.body.ends_with(&format!(
        "<!-- ayni-publication:{} -->",
        f.attempts[0].attempt_id
    )));
    assert!(claimed.command.body.contains("Acceptance criteria"));
    assert!(!claimed.command.body.contains("instructions"));
    let response = f
        .store
        .publication_worker((&f.workspace, REPOSITORY), id, 1, &uid, &Worker::Input)
        .await?;
    assert_eq!(response.source_pack, b"fixture-pack");
    let commit = "a".repeat(40);
    let tree = "b".repeat(40);
    let prepared = Worker::Prepared {
        commit_sha: commit.clone(),
        tree_sha: tree.clone(),
    };
    assert!(
        f.store
            .publication_worker((&f.workspace, REPOSITORY), id, 1, &uid, &prepared)
            .await?
            .authorized
    );
    assert!(
        f.store
            .publication_worker((&f.workspace, REPOSITORY), id, 1, &uid, &prepared)
            .await?
            .authorized
    );
    assert!(
        f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                id,
                1,
                &key(),
                &Worker::BeginCreate
            )
            .await
            .is_err()
    );
    assert!(
        f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                id,
                1,
                &uid,
                &Worker::BeginCreate
            )
            .await?
            .authorized
    );
    assert!(
        !f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                id,
                1,
                &uid,
                &Worker::BeginCreate
            )
            .await?
            .authorized
    );
    Ok((uid, commit))
}

async fn verify_retained_outcome(
    f: &Fixture,
    id: &str,
    uid: &str,
    report: &Worker,
    outcome: &PublicationOutcome,
) -> Result {
    let reopened = WorkflowStore::new(f.runtime.clone());
    assert!(
        reopened
            .publication_worker((&f.workspace, REPOSITORY), id, 2, uid, report)
            .await?
            .authorized
    );
    let snapshot = reopened
        .get_task_attempt(f.scope(), &f.attempts[0].task_id, &f.attempts[0].attempt_id)
        .await?;
    let retained = snapshot.publication.ok_or("retained")?;
    assert_eq!(retained.outcome, Some(outcome.clone()));
    assert!(snapshot.timing.publication_authorized_at.is_some());
    assert!(snapshot.timing.publication_claim_accepted_at.is_some());
    assert!(snapshot.timing.publication_result_accepted_at.is_some());
    let (runtime, runtime_driver) = connect(&f.runtime).await?;
    assert!(
        runtime
            .execute(
                "UPDATE workflow_task_publications SET command=command WHERE publication_id=$1",
                &[&id]
            )
            .await
            .is_err()
    );
    let history=runtime.query("SELECT ordinal,outcome FROM workflow_task_publication_reports WHERE publication_id=$1 ORDER BY ordinal",&[&id]).await?;
    assert_eq!(history.len(), 2);
    let uncertain: PublicationOutcome = serde_json::from_slice(&history[0].get::<_, Vec<u8>>(1))?;
    assert_eq!(uncertain.state, "uncertain");
    assert_eq!(uncertain.safe_reason, "create_response_lost");
    assert_eq!(
        serde_json::from_slice::<PublicationOutcome>(&history[1].get::<_, Vec<u8>>(1))?,
        *outcome
    );
    assert!(runtime.execute("UPDATE workflow_task_publication_reports SET outcome=outcome WHERE publication_id=$1",&[&id]).await.is_err());
    assert!(
        runtime
            .execute(
                "DELETE FROM workflow_task_publication_reports WHERE publication_id=$1",
                &[&id]
            )
            .await
            .is_err()
    );
    runtime_driver.abort();
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one integration scenario binds exact reviewed edges, accepted commits and replay"
)]
async fn maximum_upstream_selections_are_exact_and_survive_restart(f: &Fixture) -> Result {
    use ayni_orchestrator_workflow_postgres::execution::UpstreamSelection;
    let tasks = f.store.list_tasks(f.scope(), "", 32).await?.tasks;
    let dependent = tasks
        .iter()
        .find(|task| task.proposed_task_key == "task31")
        .ok_or("dependent")?;
    let mut inputs = f.attempts[0].inputs.clone();
    let blocked = f
        .store
        .prepare_task_execution(f.scope(), &key(), &dependent.id, &inputs)
        .await?;
    assert!(blocked.attempt_id.is_empty());
    assert_eq!(blocked.blockers.len(), 31);
    for (index, a) in f.attempts.iter().enumerate() {
        let commit = format!("{:040x}", index + 1);
        let run = f
            .store
            .get_task_run(f.scope(), &a.task_id, &a.attempt_id)
            .await?;
        let patch = digest(run.outcome.as_ref().ok_or("coding")?.patch.as_bytes());
        let quality = digest(&serde_json::to_vec(&run.quality.ok_or("quality")?)?);
        let receipt = f
            .store
            .start_task_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &key(),
                &patch,
                &quality,
            )
            .await?;
        let uid = key();
        let claimed = f
            .store
            .publication_supervisor(
                &f.workspace,
                REPOSITORY,
                &Supervisor::Poll {
                    workspace_id: f.workspace.clone(),
                    repository: REPOSITORY.into(),
                    pod_uid: uid.clone(),
                },
            )
            .await?
            .ok_or("publication")?;
        assert_eq!(claimed.command.publication_id, receipt.publication_id);
        f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                &receipt.publication_id,
                1,
                &uid,
                &Worker::Prepared {
                    commit_sha: commit.clone(),
                    tree_sha: "e".repeat(40),
                },
            )
            .await?;
        assert!(
            f.store
                .publication_worker(
                    (&f.workspace, REPOSITORY),
                    &receipt.publication_id,
                    1,
                    &uid,
                    &Worker::BeginCreate
                )
                .await?
                .authorized
        );
        f.store
            .publication_worker(
                (&f.workspace, REPOSITORY),
                &receipt.publication_id,
                1,
                &uid,
                &Worker::Report {
                    outcome: PublicationOutcome {
                        state: "draft".into(),
                        commit_sha: commit.clone(),
                        pr_number: index as u64 + 1,
                        pr_url: format!(
                            "https://github.com/example/publication-fixture/pull/{}",
                            index + 1
                        ),
                        pr_state: "draft".into(),
                        ..Default::default()
                    },
                },
            )
            .await?;
        inputs.upstream_selections.push(UpstreamSelection {
            task_id: a.task_id.clone(),
            attempt_id: a.attempt_id.clone(),
            commit_sha: commit,
        });
    }
    let mut partial = inputs.clone();
    partial.upstream_selections.pop();
    let partial = f
        .store
        .prepare_task_execution(f.scope(), &key(), &dependent.id, &partial)
        .await?;
    assert!(partial.attempt_id.is_empty());
    assert_eq!(partial.blockers.len(), 1);
    let mut wrong = inputs.clone();
    wrong.upstream_selections[0].commit_sha = "f".repeat(40);
    assert!(matches!(
        f.store
            .prepare_task_execution(f.scope(), &key(), &dependent.id, &wrong)
            .await,
        Err(StoreError::InvalidInput("upstream_selection"))
    ));
    wrong = inputs.clone();
    wrong.upstream_selections[0]
        .task_id
        .clone_from(&dependent.id);
    assert!(
        f.store
            .prepare_task_execution(f.scope(), &key(), &dependent.id, &wrong)
            .await
            .is_err()
    );
    let mut excessive = inputs.clone();
    excessive.upstream_selections.push(UpstreamSelection {
        task_id: key(),
        attempt_id: key(),
        commit_sha: "e".repeat(40),
    });
    assert!(matches!(
        f.store
            .prepare_task_execution(f.scope(), &key(), &dependent.id, &excessive)
            .await,
        Err(StoreError::Capacity("upstream_selections"))
    ));
    // The helper separately proves ancestry. Retain every accepted identity
    // together with the integrated source commit in the attempt and its receipt.
    inputs.source_commit = "f".repeat(40);
    let receipt_key = key();
    let prepared = f
        .store
        .prepare_task_execution(f.scope(), &receipt_key, &dependent.id, &inputs)
        .await?;
    assert!(!prepared.attempt_id.is_empty());
    assert_eq!(prepared.inputs, inputs);
    let (reader, driver) = connect(&f.runtime).await?;
    let row = reader
        .query_one(
            "SELECT inputs FROM workflow_task_attempts WHERE id=$1",
            &[&prepared.attempt_id],
        )
        .await?;
    assert_eq!(row.get::<_, Vec<u8>>(0), serde_json::to_vec(&inputs)?);
    driver.abort();
    let reopened = WorkflowStore::new(f.runtime.clone());
    assert_eq!(
        reopened
            .prepare_task_execution(f.scope(), &receipt_key, &dependent.id, &inputs)
            .await?,
        prepared
    );
    assert_eq!(
        reopened
            .get_task_execution(f.scope(), &dependent.id)
            .await?,
        Some(prepared)
    );
    let mut changed = inputs;
    changed.upstream_selections[0].commit_sha = "0".repeat(40);
    assert!(matches!(
        reopened
            .prepare_task_execution(f.scope(), &receipt_key, &dependent.id, &changed)
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    Ok(())
}
