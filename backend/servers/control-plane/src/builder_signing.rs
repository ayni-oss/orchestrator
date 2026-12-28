//! Reviewed public inputs for the one-time endorsement of the existing Ayni release.
//! No operator-provided workflow, image name or signing identity is interpolated.

pub const REPOSITORY: &str = "ayni-oss/ayni";
pub const REPOSITORY_ID: u64 = 1_375_957_858;
pub const RELEASE_COMMIT: &str = "0fe4fdf9a2981c04115ad745cfc7120eb556072b";
pub const EXECUTOR_IMAGE: &str = "ghcr.io/ayni-oss/ayni-builder@sha256:8b774fce61de2fabf024400e8f0f52033ce6f65bb8a0871cb20a0b2e6c7e8b9e";
pub const TITLE: &str = "ci(release): verify and sign the published Ayni 0.18.0 builder";
pub const PATH: &str = ".github/workflows/sign-release-builder.yml";
pub const WORKFLOW: &str = include_str!("builder_signing/sign-release-builder.yml");

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::runtime_preparation::ADMITTED_AYNI_VERSION;

    #[test]
    fn workflow_is_bound_to_the_reviewed_public_release() -> Result<(), Box<dyn std::error::Error>>
    {
        let pins: serde_json::Value =
            serde_json::from_str(include_str!("../../../../tools/xtask/ayni-tool.json"))?;
        assert_eq!(pins["cli_version"], ADMITTED_AYNI_VERSION);
        assert_eq!(pins["source_revision"], RELEASE_COMMIT);
        assert_eq!(pins["linux_arm64_executor_image"], EXECUTOR_IMAGE);
        let (image, digest) = EXECUTOR_IMAGE.split_once('@').ok_or("missing OCI digest")?;
        for line in [
            format!("  VERSION: '{ADMITTED_AYNI_VERSION}'"),
            format!("  IMAGE: {image}"),
            format!("  ARM64: {digest}"),
            format!("  SOURCE: {RELEASE_COMMIT}"),
            format!("  IDENTITY: https://github.com/{REPOSITORY}/{PATH}@refs/heads/main"),
        ] {
            assert!(WORKFLOW.lines().any(|value| value == line));
        }
        for platform in ["arm64", "amd64"] {
            let hash = pins[format!("linux_{platform}_archive_sha256")]
                .as_str()
                .ok_or("archive pin")?;
            assert!(WORKFLOW.lines().any(|line| {
                line.trim_start()
                    .starts_with(&format!("check_builder {platform} "))
                    && line.ends_with(hash)
            }));
        }
        Ok(())
    }
}
