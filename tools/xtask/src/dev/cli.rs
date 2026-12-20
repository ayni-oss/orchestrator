//! Build against the same frozen source as the deployment. Keep the current
//! executable available until the replacement and its backend are ready.
use super::{images, process};
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};
use std::{fs, os::unix::fs::PermissionsExt as _, path::Path, process::Command};
use tempfile::NamedTempFile;

pub const PATH: &str = "target/debug/orchestrator";

fn executable(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        meta.is_file() && meta.len() > 0 && meta.permissions().mode() & 0o111 != 0
    })
}

pub fn available() -> bool {
    executable(Path::new(PATH))
}

pub fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn build(source: &Path) -> Result<NamedTempFile> {
    images::capacity()?;
    // Keep an isolated Cargo cache so a controller rebuild never holds the
    // target lock needed by a concurrent status or stop command.
    let target = std::env::current_dir()?.join("target/dev-cli");
    process::run(
        Command::new("cargo")
            .current_dir(source)
            .env_remove("CARGO_BUILD_TARGET")
            .env("CARGO_TARGET_DIR", &target)
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .env("CARGO_INCREMENTAL", "0")
            .args([
                "build",
                "--locked",
                "-p",
                "ayni-orchestrator-control-plane",
                "--bin",
                "orchestrator",
            ]),
    )?;
    stage(&target.join("debug/orchestrator"), Path::new(PATH))
}

fn stage(source: &Path, destination: &Path) -> Result<NamedTempFile> {
    ensure!(executable(source), "missing executable CLI build output");
    let parent = destination
        .parent()
        .context("missing CLI target directory")?;
    fs::create_dir_all(parent)?;
    let next = NamedTempFile::new_in(parent)?;
    fs::copy(source, next.path())?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_ready_executable_replaces_the_installed_cli() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("compiled");
        let destination = directory.path().join("debug/orchestrator");
        assert!(!executable(&destination));
        fs::write(&source, "first")?;
        fs::set_permissions(&source, fs::Permissions::from_mode(0o755))?;
        stage(&source, &destination)?.persist(&destination)?;
        assert!(executable(&destination));
        let installed = digest(&destination)?;
        fs::write(&source, "next")?;
        let candidate = stage(&source, &destination)?;
        assert_eq!(fs::read_to_string(&destination)?, "first");
        assert_ne!(digest(candidate.path())?, installed);
        drop(candidate);
        assert_eq!(digest(&destination)?, installed);
        fs::set_permissions(&source, fs::Permissions::from_mode(0o644))?;
        assert!(stage(&source, &destination).is_err());
        assert_eq!(fs::read_to_string(&destination)?, "first");
        Ok(())
    }
}
