use super::{PATCH, REPOSITORY, Result, StoreError, digest, engineering, fixture_for_task, key};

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
