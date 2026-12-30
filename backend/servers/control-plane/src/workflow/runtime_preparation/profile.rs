//! Freeze deployment-owned capabilities at admission.
use ayni_environment::staged::supports_runtime_version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use tonic::Status;

#[cfg(test)]
const PROFILE_ID: &str = ayni_orchestrator_events::runtime_preparation::QUALIFIED_PROFILE_ID;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuntimeRelease {
    pub(super) ayni_version: String,
    pub(super) worker_image: String,
    pub(super) executor_image: String,
    pub(super) trusted_cli_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuntimeConfiguration {
    pub(super) profile_id: String,
    pub(super) qualified: bool,
    pub(super) platform: String,
    pub(super) ayni_version: String,
    pub(super) worker_image: String,
    pub(super) executor_image: String,
    pub(super) verifier_image: String,
    pub(super) trusted_cli_sha256: String,
    pub(super) max_cpu_millis: u32,
    pub(super) max_memory_mib: u32,
    pub(super) max_storage_mib: u32,
    pub(super) max_seconds: u32,
    pub(super) max_builds: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) additional_releases: Vec<RuntimeRelease>,
}

impl RuntimeConfiguration {
    pub fn from_environment() -> Result<Self, Status> {
        let value =
            std::env::var("ORCHESTRATOR_RUNTIME_PROFILE_JSON").map_err(|_| unavailable())?;
        Self::parse(&value)
    }

    pub fn development_only(&self) -> bool {
        self.profile_id == ayni_orchestrator_events::runtime_preparation::DEVELOPMENT_PROFILE_ID
    }

    /// Only the exact reviewed release belongs in an operation's frozen profile.
    pub fn select(mut self, version: &str) -> Result<Self, Status> {
        let releases = std::mem::take(&mut self.additional_releases);
        if self.ayni_version != version {
            let release = releases
                .into_iter()
                .find(|release| release.ayni_version == version)
                .ok_or_else(|| {
                    Status::failed_precondition(
                        "no deployment profile is configured for the exact locked Ayni version",
                    )
                })?;
            self.ayni_version = release.ayni_version;
            self.worker_image = release.worker_image;
            self.executor_image = release.executor_image;
            self.trusted_cli_sha256 = release.trusted_cli_sha256;
        }
        Ok(self)
    }

    pub fn fingerprint(&self) -> Result<String, Status> {
        if !self.additional_releases.is_empty() {
            return Err(unavailable());
        }
        let bytes = serde_json::to_vec(self).map_err(|_| unavailable())?;
        Ok(ayni_core::sha256_fingerprint(bytes))
    }

    pub fn validate_review(&self, reviewed: Option<&str>) -> Result<(), Status> {
        // Direct preparation selects deployment-owned pins. A reviewed onboarding
        // request must still match its preview, including on recovery before admission.
        if let Some(expected) = reviewed
            && self.fingerprint()? != expected
        {
            return Err(Status::failed_precondition(
                "runtime profile changed or missing, review the exact pins again",
            ));
        }
        Ok(())
    }

    fn parse(value: &str) -> Result<Self, Status> {
        if value.len() > 16_384 {
            return Err(unavailable());
        }
        let profile: Self = serde_json::from_str(value).map_err(|_| unavailable())?;
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<(), Status> {
        if !ayni_orchestrator_events::runtime_preparation::admitted_profile_identity(
            &self.profile_id,
            self.qualified,
        ) {
            return Err(unavailable());
        }
        if !matches!(self.platform.as_str(), "linux/amd64" | "linux/arm64") {
            return Err(unavailable());
        }
        image_digest(&self.verifier_image)?;
        if !self.bounded_resources() {
            return Err(unavailable());
        }
        self.validate_releases()
    }

    fn validate_releases(&self) -> Result<(), Status> {
        let primary = (
            &self.ayni_version,
            &self.worker_image,
            &self.executor_image,
            &self.trusted_cli_sha256,
        );
        let additional = self.additional_releases.iter().map(|release| {
            (
                &release.ayni_version,
                &release.worker_image,
                &release.executor_image,
                &release.trusted_cli_sha256,
            )
        });
        let mut versions = BTreeSet::new();
        let mut workers = BTreeSet::new();
        let mut executors = BTreeSet::new();
        let mut binaries = BTreeSet::new();
        for (version, worker, executor, cli) in std::iter::once(primary).chain(additional) {
            // Both tools embed an exact CLI. A registry alias cannot change its version.
            if !supports_runtime_version(version)
                || !versions.insert(version)
                || !workers.insert(image_digest(worker)?)
                || !executors.insert(image_digest(executor)?)
                || !digest(cli)
                || !binaries.insert(cli)
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    fn bounded_resources(&self) -> bool {
        (1..=64_000).contains(&self.max_cpu_millis)
            && (64..=131_072).contains(&self.max_memory_mib)
            && (64..=1_048_576).contains(&self.max_storage_mib)
            && (1..=86_400).contains(&self.max_seconds)
            && (1..=10).contains(&self.max_builds)
    }

    pub fn admit(&self, platform: &str, seconds: u32, builds: u32) -> Result<(), Status> {
        if platform != self.platform
            || seconds == 0
            || seconds > self.max_seconds
            || builds > self.max_builds
        {
            return Err(Status::invalid_argument(
                "runtime allowance exceeds the qualified deployment profile",
            ));
        }
        Ok(())
    }
}

fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

fn image_digest(value: &str) -> Result<&str, Status> {
    if !ayni_orchestrator_events::runtime_preparation::valid_tool_image_reference(value) {
        return Err(unavailable());
    }
    value
        .split_once('@')
        .map(|(_, hash)| hash)
        .ok_or_else(unavailable)
}

fn unavailable() -> Status {
    Status::failed_precondition("qualified runtime preparation profile unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::runtime_preparation::RuntimeProfile;

    fn fixture() -> RuntimeConfiguration {
        RuntimeConfiguration {
            profile_id: PROFILE_ID.into(),
            qualified: true,
            platform: "linux/amd64".into(),
            ayni_version: "0.18.0".into(),
            worker_image: format!("ghcr.io/ayni-oss/worker@sha256:{}", "1".repeat(64)),
            executor_image: format!("ghcr.io/ayni-oss/executor@sha256:{}", "2".repeat(64)),
            verifier_image: format!("ghcr.io/ayni-oss/verifier@sha256:{}", "3".repeat(64)),
            trusted_cli_sha256: format!("sha256:{}", "4".repeat(64)),
            max_cpu_millis: 2000,
            max_memory_mib: 4096,
            max_storage_mib: 16384,
            max_seconds: 3600,
            max_builds: 2,
            additional_releases: vec![],
        }
    }

    fn releases() -> RuntimeConfiguration {
        RuntimeConfiguration {
            additional_releases: vec![RuntimeRelease {
                ayni_version: "0.18.1".into(),
                worker_image: format!("ghcr.io/ayni-oss/worker@sha256:{}", "5".repeat(64)),
                executor_image: format!("ghcr.io/ayni-oss/executor@sha256:{}", "6".repeat(64)),
                trusted_cli_sha256: format!("sha256:{}", "7".repeat(64)),
            }],
            ..fixture()
        }
    }

    #[test]
    fn selection_freezes_only_the_exact_release() -> Result<(), Box<dyn std::error::Error>> {
        let config = RuntimeConfiguration::parse(&serde_json::to_string(&releases())?)?;
        assert!(config.fingerprint().is_err());
        for missing in ["", "0.18.01", "0.18.1-rc.1", "0.18.2", "0.19.0"] {
            assert!(config.clone().select(missing).is_err());
        }
        let primary = config.clone().select("0.18.0")?;
        assert_eq!(primary.fingerprint()?, fixture().fingerprint()?);
        let selected = config.clone().select("0.18.1")?;
        let bytes = serde_json::to_vec(&selected)?;
        let frozen: RuntimeProfile = serde_json::from_slice(&bytes)?;
        assert_eq!(serde_json::to_vec(&frozen)?, bytes);
        assert_eq!(
            selected.fingerprint()?,
            ayni_core::sha256_fingerprint(bytes)
        );
        assert_ne!(selected.fingerprint()?, primary.fingerprint()?);
        let approved = selected.fingerprint()?;
        selected.validate_review(Some(&approved))?;
        assert!(selected.validate_review(Some("")).is_err());
        assert!(primary.validate_review(Some(&approved)).is_err());
        let mut changed = selected.clone();
        changed.trusted_cli_sha256 = format!("sha256:{}", "f".repeat(64));
        assert!(changed.validate_review(Some(&approved)).is_err());
        changed = selected;
        changed.executor_image = primary.executor_image;
        assert!(changed.validate_review(Some(&approved)).is_err());
        let release = &config.additional_releases[0];
        assert_eq!(frozen.ayni_version, release.ayni_version);
        assert_eq!(frozen.worker_image, release.worker_image);
        assert_eq!(frozen.executor_image, release.executor_image);
        assert_eq!(frozen.trusted_cli_sha256, release.trusted_cli_sha256);
        assert_eq!(frozen.verifier_image, primary.verifier_image);
        assert_eq!(frozen.max_seconds, primary.max_seconds);
        assert_eq!(frozen.max_builds, primary.max_builds);
        Ok(())
    }

    #[test]
    fn every_release_must_be_explicit_and_unambiguous() -> Result<(), Box<dyn std::error::Error>> {
        let mut missing = serde_json::to_value(fixture())?;
        missing
            .as_object_mut()
            .ok_or("profile")?
            .remove("ayni_version");
        assert!(RuntimeConfiguration::parse(&missing.to_string()).is_err());
        for (key, bad) in [
            ("ayni_version", "0.18.0"),
            ("ayni_version", "0.18.01"),
            ("ayni_version", "0.18.1+build"),
            ("ayni_version", "0.19.0"),
            ("worker_image", "worker:latest"),
            ("executor_image", "executor:latest"),
            ("trusted_cli_sha256", "sha256:invalid"),
            ("verifier_image", "unused"),
        ] {
            let mut value = serde_json::to_value(releases())?;
            value["additional_releases"][0][key] = bad.into();
            assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
        }
        for key in ["worker_image", "executor_image", "trusted_cli_sha256"] {
            let mut value = serde_json::to_value(releases())?;
            value["additional_releases"][0][key] = value[key].clone();
            assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
        }
        Ok(())
    }

    #[test]
    fn admission_requires_an_explicit_profile_and_pinned_tooling() {
        let profile = fixture();
        assert!(profile.validate().is_ok());
        assert!(profile.admit("linux/amd64", 300, 1).is_ok());
        assert!(profile.admit("linux/arm64", 300, 1).is_err());
        assert!(profile.admit("linux/amd64", 3601, 1).is_err());
        assert!(profile.admit("linux/amd64", 300, 3).is_err());
        for field in [
            "profile_id",
            "ayni_version",
            "worker_image",
            "executor_image",
            "verifier_image",
            "trusted_cli_sha256",
        ] {
            let mut value = serde_json::to_value(&profile)
                .unwrap_or_else(|error| panic!("fixture profile: {error}"));
            value[field] = "unsupported-or-mutable".into();
            assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
        }
        let mut value = serde_json::to_value(&profile)
            .unwrap_or_else(|error| panic!("fixture profile: {error}"));
        value["qualified"] = false.into();
        assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
        value["profile_id"] =
            ayni_orchestrator_events::runtime_preparation::DEVELOPMENT_PROFILE_ID.into();
        assert!(RuntimeConfiguration::parse(&value.to_string()).is_ok());
        value["qualified"] = true.into();
        assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
        value["profile_id"] = PROFILE_ID.into();
        value["privileged_fallback"] = true.into();
        assert!(RuntimeConfiguration::parse(&value.to_string()).is_err());
    }
}
