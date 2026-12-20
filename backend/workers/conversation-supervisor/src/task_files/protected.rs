//! Protect repository-specific contract paths, tool provenance and dependency
//! inputs in addition to the name-based rules checked at plan validation.
use super::read_file;
use ayni_orchestrator_events::task_execution::{EngineeringGrant, protected_input};
use std::{collections::BTreeSet, io, path::Path};

fn collect(value: &serde_json::Value, paths: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, child) in fields {
                if matches!(key.as_str(), "path" | "contract_path" | "mount_path")
                    && let Some(path) = child.as_str()
                {
                    paths.insert(path.to_ascii_lowercase());
                }
                collect(child, paths);
            }
        }
        serde_json::Value::Array(entries) => {
            for child in entries {
                collect(child, paths);
            }
        }
        _ => {}
    }
}

fn locked_inputs(root: &Path) -> io::Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    let lock = match read_file(root, ".ayni.lock", 4 * 1024 * 1024) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(paths),
        result => result?,
    };
    // Opaque locks used for scripted execution have no declared input paths.
    // Every managed run independently requires a complete valid Ayni lock.
    if lock.trim_start().starts_with('{') {
        let value = serde_json::from_str(&lock).map_err(io::Error::other)?;
        collect(&value, &mut paths);
    }
    Ok(paths)
}

pub(super) fn check<'a>(root: &Path, paths: impl Iterator<Item = &'a str>) -> io::Result<()> {
    let protected = locked_inputs(root)?;
    for path in paths {
        if protected_input(path) || protected.contains(&path.to_ascii_lowercase()) {
            return Err(io::Error::other("write to protected repository input"));
        }
    }
    Ok(())
}

pub(super) fn grant(root: &Path, grant: &EngineeringGrant) -> io::Result<()> {
    check(
        root,
        grant
            .edit
            .iter()
            .chain(&grant.create)
            .chain(&grant.delete)
            .map(String::as_str),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_files::{
        FileChange, apply, apply_scoped, checkout_for_coding, context, git, selected_context,
        verify_candidate,
    };
    use ayni_orchestrator_events::task_execution::{TaskCommand, TaskRecoveryCommand, digest};
    use std::fs;

    fn setup(root: &Path) -> io::Result<TaskCommand> {
        let lock = r#"{"repository":{"contract_path":"controls/config.toml"},"targets":[{"dependency_locks":[{"path":"custom.txt"}]}]}"#;
        fs::create_dir(root.join("controls"))?;
        fs::write(root.join(".ayni.lock"), lock)?;
        for path in [
            "controls/config.toml",
            "custom.txt",
            "Cargo.toml",
            ".env",
            "main.rs",
        ] {
            fs::write(root.join(path), "original\n")?;
        }
        git(root, &["init", "--initial-branch=main"], None)?;
        git(root, &["add", "--force", "."], None)?;
        git(
            root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "fixture",
            ],
            None,
        )?;
        let id = git(root, &["rev-parse", "HEAD"], None)?;
        Ok(TaskCommand {
            source_commit: String::from_utf8_lossy(&id).trim().into(),
            lock_digest: digest(lock.as_bytes()),
            ..Default::default()
        })
    }

    #[test]
    fn legacy_scope_can_read_manifests_but_never_credentials_or_change_protected_inputs()
    -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let c = setup(root)?;
        let files = context(root, &c.source_commit)?;
        assert!(files.iter().any(|file| file.path == "Cargo.toml"));
        assert!(!files.iter().any(|file| file.path == ".env"));
        assert!(selected_context(root, &c.source_commit, &["Cargo.toml".into()]).is_ok());
        assert!(selected_context(root, &c.source_commit, &[".env".into()]).is_err());
        let proposal = |path: &str| FileChange {
            path: path.into(),
            content: "overwritten\n".into(),
        };
        for path in [
            "Cargo.toml",
            "controls/config.toml",
            "custom.txt",
            ".env",
            "pnpm-lock.yaml",
            "requirements.txt",
            ".github/workflows/ci.yml",
        ] {
            let changes = [proposal("main.rs"), proposal(path)];
            assert!(apply(root, &changes).is_err(), "{path}");
            assert!(
                apply_scoped(root, &changes, &["main.rs".into(), path.into()]).is_err(),
                "{path}"
            );
            assert_eq!(fs::read_to_string(root.join("main.rs"))?, "original\n");
        }
        assert!(
            apply_scoped(root, &[proposal("main.rs")], &["main.rs".into()])?
                .contains("+overwritten")
        );
        verify_candidate(root, &c)?;
        Ok(())
    }

    #[test]
    fn forged_legacy_policy_edit_is_refused_by_freeze_and_recovery() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut c = setup(root)?;
        fs::write(root.join("controls/config.toml"), "bypass\n")?;
        let patch =
            String::from_utf8(git(root, &["diff", "HEAD"], None)?).map_err(io::Error::other)?;
        assert!(!patch.is_empty());
        c.source_paths = vec!["controls/config.toml".into()];
        assert!(verify_candidate(root, &c).is_err());
        let ids = git(
            root,
            &["rev-list", "--objects", "--no-object-names", "HEAD"],
            None,
        )?;
        let pack = git(root, &["pack-objects", "--stdout"], Some(&ids))?;
        c.source_pack_digest = digest(&pack);
        c.recovery = Some(TaskRecoveryCommand {
            seed_patch_digest: digest(patch.as_bytes()),
            seed_patch: patch,
            ..Default::default()
        });
        let recovered = tempfile::tempdir()?;
        assert!(checkout_for_coding(recovered.path(), &pack, &c).is_err());
        Ok(())
    }
}
