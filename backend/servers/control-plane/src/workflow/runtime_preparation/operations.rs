use super::{RequestContext, WorkflowGrpc, profile::RuntimeConfiguration, v1};
use ayni_core::{AyniPolicy, EnvironmentLock, sha256_fingerprint};
use ayni_orchestrator_events::runtime_preparation::{
    BUILD_REPORT_KEY, BUILD_STEPS, BuildMilestone, BuildReport, FreezeInputs, FrozenFile, Operation,
};
use ayni_orchestrator_workflow_postgres::store::{
    runtime_preparations::Start, runtime_signers::Signer,
};
use tonic::Status;

pub(super) fn public(value: Operation) -> v1::RuntimePreparation {
    let live = (value.stage == "build" && value.state == "running")
        .then(|| crate::runtime_authority::progress::snapshot(&value.id, value.generation))
        .flatten();
    let retained = value
        .evidence
        .details
        .get(BUILD_REPORT_KEY)
        .map(|report| serde_json::from_str::<BuildReport>(report).unwrap_or_default());
    let complete = retained.map_or_else(
        || {
            value.builds_started > 0
                && (value.stage == "freeze_candidate"
                    || (!matches!(
                        value.stage.as_str(),
                        "acquire_source" | "discover" | "pull_existing" | "build"
                    ) && !value.evidence.unsigned_manifest_digest.is_empty()))
        },
        |report| report.complete,
    );
    let milestone = live
        .as_ref()
        .map(|progress| progress.milestone)
        .or_else(|| complete.then_some(BuildMilestone::ImageReady));
    let elapsed = live.map_or_else(
        || retained.unwrap_or_default().elapsed_ms,
        |progress| progress.elapsed_ms,
    );
    v1::RuntimePreparation {
        id: value.id,
        idempotency_key: value.idempotency_key,
        repository_id: value.repository_id,
        inspection_id: value.inspection_id,
        registry_connection_id: value.registry_connection_id,
        signer_id: value.signer_id,
        platform: value.platform,
        state: value.state,
        stage: value.stage,
        safe_reason: value.safe_reason,
        generation: value.generation,
        allow_build: value.allow_build,
        allow_replace: value.allow_replace,
        max_builds: value.max_builds,
        builds_started: value.builds_started,
        deadline_unix_ms: value.deadline_unix_ms,
        frozen_input_digest: value.frozen_input_digest,
        image_digest: value.evidence.image_digest,
        candidate_image: value.evidence.candidate_image,
        protected_content_root: value.evidence.protected_content_root,
        certificate_digest: value.evidence.certificate_digest,
        content_verified: value.evidence.content_verified,
        managed_compatible: value.evidence.managed_compatible,
        cleanup_complete: value.evidence.cleanup_complete,
        accepted_at_unix_ms: value.accepted_at_unix_ms,
        updated_at_unix_ms: value.updated_at_unix_ms,
        expected_manifest_digest: value.evidence.expected_manifest_digest,
        source_commit: value.frozen.source_commit,
        source_tree: value.frozen.source_tree,
        policy_digest: value.frozen.policy_digest,
        lock_digest: value.frozen.lock_digest,
        lock_fingerprint: value.frozen.lock_fingerprint,
        registry_destination: value.frozen.registry_destination,
        development_only: serde_json::from_str::<
            ayni_orchestrator_events::runtime_preparation::RuntimeProfile,
        >(&value.frozen.profile_json)
        .is_ok_and(|profile| {
            profile.profile_id
                == ayni_orchestrator_events::runtime_preparation::DEVELOPMENT_PROFILE_ID
        }),
        managed_check_digest: value.evidence.managed_check_digest,
        unsigned_manifest_digest: value.evidence.unsigned_manifest_digest,
        certification_layer_digest: value.evidence.certification_layer_digest,
        build_milestone: public_milestone(milestone) as i32,
        build_step_timings: BUILD_STEPS
            .into_iter()
            .zip(elapsed)
            .filter_map(|(step, elapsed)| {
                elapsed.map(|elapsed_ms| v1::RuntimeBuildStepTiming {
                    milestone: public_milestone(Some(step)) as i32,
                    elapsed_ms,
                })
            })
            .collect(),
    }
}

const fn public_milestone(milestone: Option<BuildMilestone>) -> v1::RuntimeBuildMilestone {
    use v1::RuntimeBuildMilestone as Public;
    match milestone {
        None => Public::Unspecified,
        Some(BuildMilestone::CopySource) => Public::CopySource,
        Some(BuildMilestone::VerifyInputs) => Public::VerifyInputs,
        Some(BuildMilestone::BuildImage) => Public::BuildImage,
        Some(BuildMilestone::ExportImage) => Public::ExportImage,
        Some(BuildMilestone::InspectImage) => Public::InspectImage,
        Some(BuildMilestone::ImageReady) => Public::ImageReady,
    }
}

fn start_command(value: &v1::StartRuntimePreparationRequest) -> Start<'_> {
    Start {
        key: &value.idempotency_key,
        repository_id: &value.repository_id,
        inspection_id: &value.inspection_id,
        registry_connection_id: &value.registry_connection_id,
        signer_id: &value.signer_id,
        platform: &value.platform,
        max_seconds: value.max_seconds,
        max_builds: value.max_builds,
        allow_build: value.allow_build,
        allow_replace: value.allow_replace,
    }
}

pub(super) async fn start(
    service: &WorkflowGrpc,
    context: &RequestContext,
    value: &v1::StartRuntimePreparationRequest,
) -> Result<Operation, Status> {
    start_reviewed(service, context, value, None, None).await
}

pub(super) async fn start_reviewed(
    service: &WorkflowGrpc,
    context: &RequestContext,
    value: &v1::StartRuntimePreparationRequest,
    reviewed: Option<(u64, u64)>,
    reviewed_profile: Option<&str>,
) -> Result<Operation, Status> {
    let command = start_command(value);
    if let Some(operation) = service
        .store
        .replay_runtime_start(&command)
        .await
        .map_err(|e| context.store(&e))?
    {
        return Ok(operation);
    }
    let inspected = service
        .store
        .get_runtime_inspection_by_id(&value.inspection_id)
        .await
        .map_err(|e| context.store(&e))?;
    let version = validate_inspection(&inspected, &value.repository_id)?;
    let profile = RuntimeConfiguration::from_environment()?.select(version)?;
    profile.validate_review(reviewed_profile)?;
    profile.admit(&value.platform, value.max_seconds, value.max_builds)?;
    let inputs = admission_source(service, context, value, &inspected).await?;
    let frozen = freeze_inputs(service, context, value, &profile, inputs).await?;
    service
        .store
        .start_reviewed_runtime_preparation(command, frozen, reviewed)
        .await
        .map_err(|e| context.store(&e))
}

async fn admission_source(
    service: &WorkflowGrpc,
    context: &RequestContext,
    value: &v1::StartRuntimePreparationRequest,
    inspected: &ayni_orchestrator_workflow_postgres::store::repository_inspections::Inspection,
) -> Result<super::super::repositories::RuntimeSourceInputs, Status> {
    let repository = service
        .store
        .inspection_repository(&value.repository_id)
        .await
        .map_err(|e| context.store(&e))?;
    let credential = service
        .store
        .repository_source(&repository.connection_id, inspected.connection_revision)
        .await
        .map_err(|e| context.store(&e))?;
    tokio::time::timeout(
        std::time::Duration::from_secs(25),
        super::super::runtime_source_inputs(&credential, &repository, &inspected.commit_sha),
    )
    .await
    .map_err(|_| Status::unavailable("github_unavailable"))?
    .map_err(source_error)
}

async fn freeze_inputs(
    service: &WorkflowGrpc,
    context: &RequestContext,
    value: &v1::StartRuntimePreparationRequest,
    profile: &RuntimeConfiguration,
    inputs: super::super::repositories::RuntimeSourceInputs,
) -> Result<FreezeInputs, Status> {
    let signer = service
        .store
        .get_runtime_signer(&value.signer_id)
        .await
        .map_err(|e| context.store(&e))?;
    let policy = std::str::from_utf8(&inputs.policy)
        .map_err(|_| Status::failed_precondition("committed policy is invalid"))?;
    let lock = std::str::from_utf8(&inputs.lock)
        .map_err(|_| Status::failed_precondition("committed lock is invalid"))?;
    validate_trust(policy, lock, &signer, &profile.ayni_version)?;
    Ok(FreezeInputs {
        expected_signer_revision: signer.revision,
        source_tree: inputs.tree_sha,
        policy: policy.into(),
        lock: lock.into(),
        sources: inputs
            .files
            .into_iter()
            .map(|(path, content)| FrozenFile {
                path,
                digest: sha256_fingerprint(&content),
                content,
            })
            .collect(),
        profile_json: serde_json::to_string(profile)
            .map_err(|_| Status::internal("runtime profile serialization failed"))?,
    })
}

fn validate_inspection<'a>(
    inspection: &'a ayni_orchestrator_workflow_postgres::store::repository_inspections::Inspection,
    repository_id: &str,
) -> Result<&'a str, Status> {
    if inspection.repository_id != repository_id || inspection.state != "completed" {
        return Err(Status::failed_precondition(
            "completed frozen repository inspection required",
        ));
    }
    let result = inspection.result.as_ref().ok_or_else(|| {
        Status::failed_precondition("completed frozen repository inspection required")
    })?;
    if !ayni_environment::staged::supports_runtime_version(&result.ayni_version) {
        return Err(Status::failed_precondition(
            "a stable Ayni 0.18.x lock is required",
        ));
    }
    if result.findings.iter().any(|finding| {
        !matches!(
            finding.code.as_str(),
            "adapter_discovery_pending" | "runtime_verification_pending"
        )
    }) {
        return Err(Status::failed_precondition(
            "resolve retained static inspection findings before runtime preparation",
        ));
    }
    Ok(&result.ayni_version)
}

fn validate_trust(
    policy: &str,
    lock: &str,
    signer: &Signer,
    expected_version: &str,
) -> Result<(), Status> {
    let invalid = || {
        Status::failed_precondition(
            "selected signer must match the committed nonempty certificate trust policy and lock",
        )
    };
    if !signer.enabled || signer.key_id == "unsigned" {
        return Err(invalid());
    }
    let policy = AyniPolicy::parse(policy).map_err(|_| invalid())?;
    let trust = policy
        .environment_certificate_trust_policy()
        .map_err(|_| invalid())?;
    let lock: EnvironmentLock = serde_json::from_str(lock).map_err(|_| invalid())?;
    if lock.ayni_version() != expected_version {
        return Err(Status::failed_precondition(
            "source lock differs from the selected Ayni release",
        ));
    }
    let key = decode_public_key(&signer.public_key).ok_or_else(invalid)?;
    if trust.is_empty()
        || !trust.trusts_key(&signer.key_id, &key)
        || trust.fingerprint() != lock.certificate_trust_policy().fingerprint
    {
        return Err(invalid());
    }
    Ok(())
}

fn decode_public_key(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, output) in bytes.iter_mut().enumerate() {
        *output = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

fn source_error(reason: &'static str) -> Status {
    match reason {
        "github_unavailable" | "github_rate_limited" => Status::unavailable(reason),
        "github_access_denied"
        | "github_authentication_failed"
        | "github_key_invalid"
        | "github_repository_unavailable" => Status::permission_denied(reason),
        _ => Status::failed_precondition(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn public_keys_require_exact_canonical_bytes() {
        assert_eq!(decode_public_key(&"01".repeat(32)), Some([1; 32]));
        for value in [
            "a".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            assert!(decode_public_key(&value).is_none());
        }
    }

    #[test]
    fn admission_does_not_treat_completed_inspection_as_resolved_findings() {
        use ayni_orchestrator_workflow_postgres::store::repository_inspections::{
            Finding, Inspection, InspectionResult,
        };
        let mut inspection = Inspection {
            id: "inspection".into(),
            idempotency_key: "request".into(),
            repository_id: "repository".into(),
            connection_revision: 1,
            commit_sha: "a".repeat(40),
            state: "completed".into(),
            safe_reason: String::new(),
            result: Some(InspectionResult {
                policy_digest: String::new(),
                lock_digest: String::new(),
                lock_fingerprint: String::new(),
                ayni_version: "0.18.0".into(),
                lock_schema: String::new(),
                tools: vec![],
                trust_key_ids: vec![],
                trusted_public_keys: std::collections::BTreeMap::new(),
                findings: vec![Finding {
                    code: "adapter_discovery_pending".into(),
                    path: ".ayni.lock".into(),
                    action: String::new(),
                }],
            }),
            accepted_at_unix_ms: 0,
            updated_at_unix_ms: 0,
        };
        assert!(validate_inspection(&inspection, "repository").is_ok());
        assert!(validate_inspection(&inspection, "another-repository").is_err());
        for version in ["0.18.0", "0.18.1", "0.18.314"] {
            inspection
                .result
                .as_mut()
                .unwrap_or_else(|| panic!("fixture result"))
                .ayni_version = version.into();
            assert_eq!(
                validate_inspection(&inspection, "repository").ok(),
                Some(version)
            );
        }
        for unsupported in ["0.17.1", "0.18.0-rc.1", "0.18.01", "0.19.0"] {
            inspection
                .result
                .as_mut()
                .unwrap_or_else(|| panic!("fixture result"))
                .ayni_version = unsupported.into();
            let Err(error) = validate_inspection(&inspection, "repository") else {
                panic!("unexpected admission of {unsupported}");
            };
            assert_eq!(error.code(), tonic::Code::FailedPrecondition);
            assert!(error.message().contains("0.18.x"));
        }
        inspection
            .result
            .as_mut()
            .unwrap_or_else(|| panic!("fixture result"))
            .ayni_version = "0.18.0".into();
        inspection
            .result
            .as_mut()
            .unwrap_or_else(|| panic!("fixture result"))
            .findings
            .push(Finding {
                code: "trust_required".into(),
                path: ".ayni.toml".into(),
                action: String::new(),
            });
        assert!(validate_inspection(&inspection, "repository").is_err());
        inspection.result = None;
        assert!(validate_inspection(&inspection, "repository").is_err());
    }
}
