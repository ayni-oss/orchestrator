#![allow(clippy::unwrap_used)]
use super::*;
use ayni_core::EnvironmentCertificate;
use ed25519_dalek::SigningKey;
use std::collections::BTreeMap;

fn certificate() -> (Vec<u8>, EnvironmentCertificateTrustPolicy) {
    certificate_for("0.18.0")
}

fn certificate_for(version: &str) -> (Vec<u8>, EnvironmentCertificateTrustPolicy) {
    let key = SigningKey::from_bytes(&[42_u8; 32]);
    let trust = EnvironmentCertificateTrustPolicy::new(BTreeMap::from([(
        "fixture".into(),
        ayni_core::lower_hex(key.verifying_key().as_bytes()),
    )]))
    .unwrap();
    let payload = EnvironmentCertificate::new(
        format!("sha256:{}", "a".repeat(64)),
        "linux/arm64",
        version,
        format!("sha256:{}", "b".repeat(64)),
        format!("sha256:{}", "c".repeat(64)),
    )
    .unwrap();
    let envelope = EnvironmentCertificateEnvelope::sign(payload, "fixture", &key).unwrap();
    let mut bytes = serde_json::to_vec(&envelope).unwrap();
    bytes.push(b'\n');
    (bytes, trust)
}

#[test]
fn signed_certificates_must_match_the_exact_supported_patch() {
    for (version, other) in [("0.18.0", "0.18.1"), ("0.18.1", "0.18.0")] {
        let (bytes, trust) = certificate_for(version);
        verify_certificate(&bytes, &trust, "linux/arm64", version).unwrap();
        assert_eq!(
            verify_certificate(&bytes, &trust, "linux/arm64", other).unwrap_err(),
            Reason::UnsupportedAyniVersion
        );
    }
    for version in ["0.17.1", "0.18.0-rc.1", "0.19.0"] {
        let (bytes, trust) = certificate_for(version);
        assert_eq!(
            verify_certificate(&bytes, &trust, "linux/arm64", version).unwrap_err(),
            Reason::UnsupportedAyniVersion
        );
    }
}

#[test]
fn genuine_signature_rejects_modified_claims_and_wrong_trust() {
    let (bytes, trust) = certificate();
    let mut envelope = decode_certificate(&bytes).unwrap();
    envelope.verify(&trust).unwrap();
    envelope.certificate.protected_content_root = format!("sha256:{}", "d".repeat(64));
    assert!(envelope.verify(&trust).is_err());
    let wrong_trust = {
        let key = SigningKey::from_bytes(&[43_u8; 32]);
        EnvironmentCertificateTrustPolicy::new(BTreeMap::from([(
            "fixture".into(),
            ayni_core::lower_hex(key.verifying_key().as_bytes()),
        )]))
        .unwrap()
    };
    assert!(
        decode_certificate(&bytes)
            .unwrap()
            .verify(&wrong_trust)
            .is_err()
    );
}

#[test]
fn malformed_noncanonical_and_wrong_schema_metadata_are_rejected() {
    let (bytes, _) = certificate();
    assert_eq!(
        decode_certificate(b"{}").unwrap_err(),
        Reason::CertificateInvalid
    );
    let mut spaced = bytes.clone();
    spaced.push(b'\n');
    assert_eq!(
        decode_certificate(&spaced).unwrap_err(),
        Reason::CertificateInvalid
    );
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    value["certificate"]["schema_version"] = "99".into();
    assert_eq!(
        decode_certificate(&serde_json::to_vec(&value).unwrap()).unwrap_err(),
        Reason::CertificateInvalid
    );
}

#[test]
fn metadata_reads_reject_oversized_files_and_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("runtime.json");
    let (bytes, _) = certificate();
    fs::write(&path, &bytes).unwrap();
    assert_eq!(bounded(&path, bytes.len() as u64, false).unwrap(), bytes);
    assert_eq!(
        bounded(&path, 1, false).unwrap_err(),
        Reason::InputBoundsExceeded
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(ayni_environment::MAX_CERTIFICATE_BYTES + 1)
        .unwrap();
    assert_eq!(
        bounded(&path, ayni_environment::MAX_CERTIFICATE_BYTES, false).unwrap_err(),
        Reason::InputBoundsExceeded
    );
    #[cfg(unix)]
    {
        let link = root.join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(
            bounded(&link, 1024, false).unwrap_err(),
            Reason::InputPathUnsupported
        );
        let directory = root.join("nested");
        std::os::unix::fs::symlink(&root, &directory).unwrap();
        assert_eq!(
            bounded(&directory.join("runtime.json"), 1024, false).unwrap_err(),
            Reason::InputPathUnsupported
        );
    }
}

#[test]
fn executable_is_hashed_without_execution_and_requires_the_trusted_exact_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("never-execute");
    fs::write(&path, b"candidate bytes, not an executable").unwrap();
    let expected = sha256_fingerprint(b"candidate bytes, not an executable");
    assert_eq!(
        executable_digest(&path, &expected, false).unwrap(),
        expected
    );
    fs::write(&path, b"modified candidate").unwrap();
    assert_eq!(
        executable_digest(&path, &expected, false).unwrap_err(),
        Reason::CliDigestMismatch
    );
}

#[test]
fn trusted_cli_identity_is_required_and_unknown_flags_are_rejected() {
    assert_eq!(
        Options::parse(Vec::new()).unwrap_err(),
        Reason::ExpectedCliDigestRequired
    );
    let mut args = vec![
        "--expected-cli-sha256".into(),
        format!("sha256:{}", "0".repeat(64)),
    ];
    assert_eq!(
        Options::parse(args.clone()).unwrap_err(),
        Reason::UnsupportedAyniVersion
    );
    args.push("--expected-ayni-version".into());
    for version in ["0.18.0", "0.18.1", "0.18.127"] {
        let parsed = Options::parse(args.iter().cloned().chain([version.into()])).unwrap();
        assert_eq!(parsed.expected_ayni_version, version);
    }
    for version in ["0.18.x", "0.18.01", "0.19.0", "0.18.1-rc.1"] {
        assert_eq!(
            Options::parse(args.iter().cloned().chain([version.into()])).unwrap_err(),
            Reason::UnsupportedAyniVersion
        );
    }
    assert_eq!(
        Options::parse(["--execute".into(), "candidate".into()]).unwrap_err(),
        Reason::InvalidArguments
    );
}

#[test]
fn official_fixture_inputs_validate_with_matching_public_trust() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../dev/fixtures/runtime-preparation/source")
        .canonicalize()
        .unwrap();
    let lock = ayni_environment::read_lock(&root).unwrap();
    let pins: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tools/xtask/ayni-tool.json")).unwrap();
    assert_eq!(lock.ayni_version(), pins["cli_version"].as_str().unwrap());
    assert!(supports_runtime_version(lock.ayni_version()));
    let policy = AyniPolicy::parse(&fs::read_to_string(root.join(".ayni.toml")).unwrap()).unwrap();
    let trust = policy.environment_certificate_trust_policy().unwrap();
    assert!(!trust.is_empty());
    assert_eq!(
        trust.fingerprint(),
        lock.certificate_trust_policy().fingerprint
    );
}

#[test]
fn missing_public_trust_is_rejected_before_lock_or_candidate_evaluation() {
    let root = tempfile::tempdir().unwrap();
    let policy = include_str!("../../../../dev/fixtures/runtime-preparation/source/.ayni.toml");
    let policy = policy
        .lines()
        .filter(|line| !line.starts_with("environment ="))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(root.path().join(".ayni.toml"), policy).unwrap();
    // An intentionally malformed lock proves trust is rejected before lock parsing.
    fs::write(root.path().join(".ayni.lock"), b"not a lock").unwrap();
    let evidence = verify(&Options {
        source: root.path().into(),
        expected_platform: "linux/arm64".into(),
        expected_cli_sha256: format!("sha256:{}", "0".repeat(64)),
        expected_ayni_version: "0.18.0".into(),
    });
    assert_eq!(evidence.state, "invalid");
    assert_eq!(evidence.reason, Reason::TrustRequired);
    assert!(evidence.executable_digest.is_empty());
    assert!(evidence.policy_digest.starts_with("sha256:"));
}

#[test]
fn protected_archives_share_a_total_budget_and_keep_the_cli_bound() {
    let group = "a".repeat(64);
    let base = Path::new("/opt/ayni/preparation").join(&group);
    let limit = 1024 * 1024 * 1024;
    for name in ["cache.tar", "outputs.tar"] {
        let archive = base.join(name);
        assert_eq!(charge_protected_file(&archive, limit, 0), Ok(limit));
        assert_eq!(
            charge_protected_file(&archive, limit + 1, 0),
            Err(Reason::InputBoundsExceeded)
        );
        assert_eq!(
            charge_protected_file(&archive, limit, PROTECTED_TOTAL_BYTES - limit + 1),
            Err(Reason::InputBoundsExceeded)
        );
    }
    for path in [
        PathBuf::from(EXECUTABLE),
        base.join("tool"),
        base.join("nested/cache.tar"),
        PathBuf::from("/opt/ayni/preparation/other/outputs.tar"),
    ] {
        assert_eq!(
            charge_protected_file(&path, EXECUTABLE_BYTES + 1, 0),
            Err(Reason::InputBoundsExceeded)
        );
    }
}

#[test]
fn source_preflight_rejects_oversized_inputs_before_upstream_reads() {
    let temp = tempfile::tempdir().unwrap();
    let file = fs::File::create(temp.path().join("input")).unwrap();
    file.set_len(SOURCE_FILE_BYTES + 1).unwrap();
    assert_eq!(
        bound_source(temp.path()).unwrap_err(),
        Reason::InputBoundsExceeded
    );
}

#[test]
fn official_lock_rejects_changed_frozen_source_bytes() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../dev/fixtures/runtime-preparation/source");
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for name in [
        ".ayni.toml",
        ".ayni.lock",
        "package.json",
        "package-lock.json",
        "index.js",
    ] {
        fs::copy(fixture.join(name), root.join(name)).unwrap();
    }
    ayni_environment::read_lock(&root).unwrap();
    let mut manifest = fs::read(root.join("package.json")).unwrap();
    manifest.push(b'\n');
    fs::write(root.join("package.json"), manifest).unwrap();
    assert!(ayni_environment::read_lock(&root).is_err());
}
