use super::{
    Fixture, PublicationOutcome, Result, StoreError, Supervisor, Uuid, Worker, engineering, key,
};
use ayni_orchestrator_workflow_postgres::store::{
    connections::SaveGithub,
    repositories::{Connect, ObservedRepository},
};

async fn connect_catalog(f: &Fixture, full_name: &str) -> Result<String> {
    let source = f
        .store
        .save_github_connection(SaveGithub {
            key: &key(),
            id: "",
            expected: 0,
            name: "Publication access",
            app_id: "123",
            private_key_pem: "publication-fixture-not-a-real-key",
        })
        .await?;
    f.store.finish_github_validation(&source.id, "").await?;
    let command = key();
    let provider_repository_id = u64::try_from(Uuid::new_v4().as_u128() % 1_000_000_000_000)? + 1;
    f.store
        .begin_repository_connect(Connect {
            key: &command,
            connection_id: &source.connection_id,
            expected_revision: 1,
            installation_id: 123,
            provider_repository_id,
        })
        .await?;
    let result = f
        .store
        .finish_repository_connect(
            &command,
            Ok(ObservedRepository {
                provider_repository_id,
                full_name: full_name.into(),
                default_branch: "alpha".into(),
                private: true,
            }),
        )
        .await?;
    Ok(result.repository.ok_or("catalog repository missing")?.id)
}

async fn grant(f: &Fixture, repository: &str) -> Result {
    f.store
        .set_workspace_repository(&key(), &f.workspace, repository, true)
        .await?;
    f.store
        .associate_repository(&key(), &f.workspace, &f.project, repository)
        .await?;
    Ok(())
}

async fn claim(f: &Fixture, url: &str, uid: &str) -> Result<String> {
    let a = &f.attempts[0];
    let preview = f
        .store
        .review_task_publication(f.scope(), &a.task_id, &a.attempt_id)
        .await?;
    let unbound = f.store.clone().with_catalog_publisher(|_, _, _| None);
    let digest = preview.command.review_digest()?;
    assert_eq!(preview.command.author_name, "test[bot]");
    assert!(
        preview
            .command
            .commit_message
            .contains("Signed-off-by: test[bot] <42+test[bot]@users.noreply.github.com>")
    );
    let command = key();
    let patch = &preview.command.patch_digest;
    let quality = &preview.command.quality_digest;
    assert!(matches!(
        unbound
            .start_reviewed_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &command,
                (patch, quality, &digest),
            )
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    assert!(matches!(
        f.store
            .start_reviewed_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &command,
                (patch, quality, "different")
            )
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let receipt = f
        .store
        .start_reviewed_publication(
            f.scope(),
            &a.task_id,
            &a.attempt_id,
            &command,
            (patch, quality, &digest),
        )
        .await?;
    assert_eq!(
        unbound
            .start_reviewed_publication(
                f.scope(),
                &a.task_id,
                &a.attempt_id,
                &command,
                (patch, quality, &digest),
            )
            .await?,
        receipt
    );
    let claimed = f
        .store
        .publication_supervisor(
            &f.workspace,
            url,
            &Supervisor::Poll {
                workspace_id: f.workspace.clone(),
                repository: url.into(),
                pod_uid: uid.into(),
            },
        )
        .await?
        .ok_or("claim missing")?;
    assert_eq!(claimed.command.publication_id, receipt.publication_id);
    Ok(receipt.publication_id)
}

async fn verify_research(f: &Fixture, publication_id: &str, repository: &str) -> Result {
    use ayni_orchestrator_workflow_postgres::store::research::{Admission, Request};
    let scope = f.scope();
    let request = Request {
        scope,
        publication_id,
        key: &key(),
        content: "Revise the original PR",
        repository_id: "",
        branch: "",
    };
    assert!(matches!(
        f.store.research_target(request).await,
        Err(StoreError::TaskExecutionConflict)
    ));
    grant(f, repository).await?;
    let Admission::Resolve(target) = f.store.research_target(request).await? else {
        return Err("unexpected replay".into());
    };
    assert_eq!(target.snapshot.repository_id, repository);
    assert_eq!(target.snapshot.publication_id, publication_id);
    assert_eq!(
        target.snapshot.source_ref,
        format!("refs/heads/task/{publication_id}")
    );
    let task = f.store.get_task(scope, &f.attempts[0].task_id).await?;
    assert_eq!(target.snapshot.follows_plan_id, task.plan_id);

    let other = f
        .store
        .create_conversation(&key(), &f.workspace, &f.project, "Different request")
        .await?
        .resource;
    let foreign = Request {
        scope: ayni_orchestrator_workflow_postgres::plans::PlanScope {
            conversation: &other.id,
            ..scope
        },
        ..request
    };
    assert!(matches!(
        f.store.research_target(foreign).await,
        Err(StoreError::NotFound)
    ));
    Ok(())
}

async fn signing_permit(f: &Fixture, binding: (&str, &str), id: &str, uid: &str) -> Result {
    let permit = Worker::BeginSigning {
        tree_sha: "c".repeat(40),
    };
    for expected in [true, false] {
        assert_eq!(
            f.store
                .publication_worker(binding, id, 1, uid, &permit)
                .await?
                .authorized,
            expected
        );
    }
    for denied in [
        Worker::Prepared {
            commit_sha: "b".repeat(40),
            tree_sha: "c".repeat(40),
        },
        Worker::Verified {
            bot_login: "another[bot]".into(),
            bot_user_id: "42".into(),
            commit_sha: "b".repeat(40),
            tree_sha: "c".repeat(40),
        },
        Worker::Verified {
            bot_login: "test[bot]".into(),
            bot_user_id: "42".into(),
            commit_sha: "b".repeat(40),
            tree_sha: "d".repeat(40),
        },
    ] {
        assert!(matches!(
            f.store
                .publication_worker(binding, id, 1, uid, &denied)
                .await,
            Err(StoreError::TaskExecutionConflict)
        ));
    }
    Ok(())
}

fn with_publisher(mut f: Fixture) -> Fixture {
    f.store = f.store.with_catalog_publisher(|workspace, url, id| {
        Some(ayni_orchestrator_events::task_publication::AppBinding {
            workspace_id: workspace.into(),
            repository: url.into(),
            catalog_repository_id: id.into(),
            bot_login: "test[bot]".into(),
            bot_user_id: "42".into(),
        })
    });
    f
}

async fn enqueue(f: &Fixture, index: usize) -> Result<String> {
    let a = &f.attempts[index];
    let command = f
        .store
        .review_task_publication(f.scope(), &a.task_id, &a.attempt_id)
        .await?
        .command;
    let receipt = f
        .store
        .start_reviewed_publication(
            f.scope(),
            &a.task_id,
            &a.attempt_id,
            &key(),
            (
                &command.patch_digest,
                &command.quality_digest,
                &command.review_digest()?,
            ),
        )
        .await?;
    Ok(receipt.publication_id)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with separate runtime role"]
async fn uncertain_signed_publications_yield_to_other_writes_and_stay_read_only() -> Result {
    let name = format!("example/queue-{}", key());
    let url = format!("https://github.com/{name}.git");
    let f = with_publisher(super::fixture(3, None, &url).await?);
    let catalog = connect_catalog(&f, &name).await?;
    grant(&f, &catalog).await?;
    let uid = key();
    let binding = (f.workspace.as_str(), url.as_str());
    let first = claim(&f, &url, &uid).await?;
    let second = enqueue(&f, 1).await?;
    signing_permit(&f, binding, &first, &uid).await?;
    let verified = Worker::Verified {
        bot_login: "test[bot]".into(),
        bot_user_id: "42".into(),
        commit_sha: "b".repeat(40),
        tree_sha: "c".repeat(40),
    };
    for request in [&verified, &Worker::BeginCreate] {
        assert!(
            f.store
                .publication_worker(binding, &first, 1, &uid, request)
                .await?
                .authorized
        );
    }
    // A lost push response followed by a poll from the same Pod is read-only.
    let poll = Supervisor::Poll {
        workspace_id: f.workspace.clone(),
        repository: url.clone(),
        pod_uid: uid.clone(),
    };
    let next = || f.store.publication_supervisor(&f.workspace, &url, &poll);
    let recovery = next().await?.ok_or("recovery missing")?;
    assert_eq!(recovery.state, "uncertain");
    assert_eq!(recovery.command.publication_id, first);
    let unavailable = Worker::Report {
        outcome: PublicationOutcome {
            state: "uncertain".into(),
            safe_reason: "publication_ref_uncertain".into(),
            commit_sha: recovery.commit_sha.clone(),
            ..Default::default()
        },
    };
    f.store
        .publication_worker(binding, &first, 1, &uid, &unavailable)
        .await?;
    let writer = next().await?.ok_or("queued writer was starved")?;
    assert_eq!(writer.command.publication_id, second);
    assert_eq!(writer.state, "claimed");
    let a = &f.attempts[1];
    f.store
        .cancel_task_publication(f.scope(), &a.task_id, &a.attempt_id, &key())
        .await?;

    // A due recheck also takes its turn before later arrivals. Its renewed
    // lease then yields again, without ever permitting a second ref update.
    let (db, driver) = super::connect(&f.admin).await?;
    db.execute("UPDATE workflow_task_publications SET lease_until=clock_timestamp()-interval '1 second' WHERE publication_id=$1",&[&first]).await?;
    driver.abort();
    let third = enqueue(&f, 2).await?;
    let reread = next().await?.ok_or("recheck was starved")?;
    assert_eq!(reread.state, "uncertain");
    assert_eq!(reread.command, recovery.command);
    assert_eq!(reread.commit_sha, recovery.commit_sha);
    assert_eq!(reread.tree_sha, recovery.tree_sha);
    assert!(
        !f.store
            .publication_worker(binding, &first, 1, &uid, &Worker::BeginCreate)
            .await?
            .authorized
    );
    assert!(matches!(
        f.store
            .publication_worker(binding, &first, 1, &uid, &verified)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let writer = next().await?.ok_or("later writer missing")?;
    assert_eq!(writer.command.publication_id, third);
    assert_eq!(writer.state, "claimed");
    let found = Worker::Report {
        outcome: PublicationOutcome {
            state: "draft".into(),
            commit_sha: recovery.commit_sha,
            pr_number: 1,
            pr_url: format!("https://github.com/{name}/pull/1"),
            pr_state: "draft".into(),
            ..Default::default()
        },
    };
    let resolved = f
        .store
        .publication_worker(binding, &first, 1, &uid, &found)
        .await?;
    assert_eq!(resolved.run.ok_or("receipt missing")?.state, "draft");
    let a = &f.attempts[2];
    f.store
        .cancel_task_publication(f.scope(), &a.task_id, &a.attempt_id, &key())
        .await?;
    Ok(())
}

pub async fn prove() -> Result {
    // The completed helper task becomes catalog-backed before publication review.
    let full_name = format!("example/membership-{}", key());
    let url = format!("https://github.com/{full_name}.git");
    let f = engineering::verified(&url).await?;
    let repository = connect_catalog(&f, &full_name).await?;
    grant(&f, &repository).await?;
    let attempt = &f.attempts[0];
    assert!(matches!(
        f.store
            .review_task_publication(f.scope(), &attempt.task_id, &attempt.attempt_id)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    let f = with_publisher(f);
    let uid = key();
    let id = &claim(&f, &url, &uid).await?;
    let binding = (f.workspace.as_str(), url.as_str());
    let a = &f.attempts[0];
    assert!(
        f.store
            .publication_worker(binding, id, 1, &uid, &Worker::Input)
            .await?
            .authorized
    );
    signing_permit(&f, binding, id, &uid).await?;
    let prepared = Worker::Verified {
        bot_login: "test[bot]".into(),
        bot_user_id: "42".into(),
        commit_sha: "b".repeat(40),
        tree_sha: "c".repeat(40),
    };
    // Verification and the subsequent visible write both require a current grant.
    for expected in ["claimed", "prepared"] {
        f.store
            .set_workspace_repository(&key(), &f.workspace, &repository, false)
            .await?;
        assert!(matches!(
            f.store
                .publication_worker(binding, id, 1, &uid, &prepared)
                .await,
            Err(StoreError::TaskExecutionConflict)
        ));
        let run = f
            .store
            .get_task_publication(f.scope(), &a.task_id, &a.attempt_id)
            .await?
            .ok_or("publication missing")?;
        assert_eq!(run.state, expected);
        grant(&f, &repository).await?;
        assert!(
            f.store
                .publication_worker(binding, id, 1, &uid, &prepared)
                .await?
                .authorized
        );
    }
    assert!(
        f.store
            .publication_worker(binding, id, 1, &uid, &Worker::BeginCreate)
            .await?
            .authorized
    );
    assert!(matches!(
        f.store
            .publication_worker(binding, id, 1, &uid, &prepared)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    // Revocation cannot discard an external result or its exact report replay.
    f.store
        .set_workspace_repository(&key(), &f.workspace, &repository, false)
        .await?;
    let report = Worker::Report {
        outcome: PublicationOutcome {
            state: "draft".into(),
            commit_sha: "b".repeat(40),
            pr_number: 1,
            pr_url: format!("https://github.com/{full_name}/pull/1"),
            pr_state: "draft".into(),
            ..Default::default()
        },
    };
    for _ in 0..2 {
        assert!(
            f.store
                .publication_worker(binding, id, 1, &uid, &report)
                .await?
                .authorized
        );
    }
    verify_research(&f, id, &repository).await
}
