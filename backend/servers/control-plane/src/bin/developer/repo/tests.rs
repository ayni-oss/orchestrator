use super::*;

#[test]
fn branch_moves_or_configuration_changes_require_reinspection() {
    let source = inspect::Source {
        repository: v1::Repository {
            id: "repo".into(),
            ..Default::default()
        },
        revision: 4,
        branch: "alpha".into(),
        commit: "a".repeat(40),
    };
    let mut snapshot = v1::RepositoryInspection {
        repository_id: "repo".into(),
        connection_revision: 4,
        commit_sha: "a".repeat(40),
        state: "completed".into(),
        result: Some(v1::RepositoryInspectionResult {
            lock_digest: "lock".into(),
            policy_digest: "policy".into(),
            lock_fingerprint: "fingerprint".into(),
            findings: vec![v1::RepositoryInspectionFinding {
                code: "runtime_verification_pending".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(checked_inputs(&source, &snapshot).is_ok());
    snapshot.commit_sha = "b".repeat(40);
    assert!(checked_inputs(&source, &snapshot).is_err());
    snapshot.commit_sha.clone_from(&source.commit);
    snapshot.connection_revision += 1;
    assert!(checked_inputs(&source, &snapshot).is_err());
    snapshot.connection_revision = source.revision;
    snapshot
        .result
        .get_or_insert_default()
        .findings
        .push(v1::RepositoryInspectionFinding {
            code: "locked_input_missing".into(),
            ..Default::default()
        });
    assert!(checked_inputs(&source, &snapshot).is_err());
}

#[test]
fn selected_signer_must_be_enabled_and_match_the_committed_key() -> Result<()> {
    let mut input = v1::RepositoryInspectionResult::default();
    input
        .trusted_public_keys
        .insert("local".into(), "public".into());
    let signer = |id: &str| v1::RuntimeSigner {
        id: id.into(),
        key_id: "local".into(),
        public_key: "public".into(),
        enabled: true,
        revision: 1,
        ..Default::default()
    };
    let mut signers = vec![signer("a"), signer("b")];
    assert!(choose_signer(&signers, &input, None).is_err());
    assert_eq!(choose_signer(&signers, &input, Some("b"))?.id, "b");
    signers[1].enabled = false;
    assert!(choose_signer(&signers, &input, Some("b")).is_err());
    signers[0].public_key = "changed".into();
    assert!(choose_signer(&signers, &input, None).is_err());
    Ok(())
}

#[test]
fn registry_preview_uses_the_package_and_locked_platform_tag() -> Result<()> {
    let fingerprint = format!("sha256:{}", "a".repeat(64));
    let image = image_reference(
        "ghcr.io/team",
        "different/Source",
        "linux/arm64",
        &fingerprint,
    )?;
    assert_eq!(
        image,
        format!("ghcr.io/team/source:ayni-arm64-{}", "a".repeat(64))
    );
    Ok(())
}

#[test]
fn receipt_replay_cannot_rebind_the_reviewed_build() {
    let settings = v1::StartRepositoryRuntimeRequest {
        repository_id: "catalog".into(),
        expected_commit_sha: "a".repeat(40),
        expected_profile_digest: format!("sha256:{}", "a".repeat(64)),
        expected_registry_revision: 2,
        expected_signer_revision: 3,
        allow_build: true,
        max_builds: 1,
        max_seconds: 1800,
        ..Default::default()
    };
    let request = v1::StartRepositoryRuntimeRequest {
        idempotency_key: "review".into(),
        ..settings.clone()
    };
    let mut receipt = v1::RepositoryRuntimeRun {
        id: "run".into(),
        idempotency_key: "review".into(),
        state: "resolving".into(),
        settings: Some(settings),
        ..Default::default()
    };
    assert!(check_receipt(&request, &receipt).is_ok());
    receipt
        .settings
        .get_or_insert_default()
        .expected_profile_digest
        .clear();
    assert!(check_receipt(&request, &receipt).is_err());
    receipt
        .settings
        .get_or_insert_default()
        .expected_profile_digest = request.expected_profile_digest.clone();
    receipt.settings.get_or_insert_default().allow_replace = true;
    assert!(check_receipt(&request, &receipt).is_err());
}
