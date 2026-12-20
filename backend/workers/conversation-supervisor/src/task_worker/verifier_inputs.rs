//! Keep the verifier independent from the candidate's managed-test artifacts.
use super::Result;
use rustix::fs::{Mode, OFlags, open, openat};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read as _},
    os::unix::fs::PermissionsExt as _,
    path::Path,
};

/// Ayni restores the dependency cache on every launch. Its preparation markers
/// signal that the checkout itself is already materialized, so it can be mounted
/// read-only. Copy just validated markers before running any managed tests.
pub(super) fn markers(from: &Path, to: &Path, fingerprint: &str) -> Result {
    let prepared = from.join("prepared");
    match fs::symlink_metadata(&prepared) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_dir() => {}
        _ => return Err("invalid runtime preparation directory".into()),
    }
    let target = to.join("prepared");
    fs::create_dir_all(&target)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o777))?;
    let expected = format!("{fingerprint}\n");
    for (count, entry) in fs::read_dir(prepared)?.enumerate() {
        let entry = entry?;
        if count >= 1024 {
            return Err("too many preparation markers".into());
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid marker")?;
        if name == "lock" {
            continue;
        }
        if name.len() != 64
            || !name.bytes().all(|b| b.is_ascii_hexdigit())
            || !entry.file_type()?.is_file()
            || entry.metadata()?.len() > 256
            || fs::read_to_string(entry.path())? != expected
        {
            return Err("invalid runtime preparation marker".into());
        }
        fs::write(target.join(name), &expected)?;
    }
    Ok(())
}

/// Freeze all programs before the first case. Test commands and submitted
/// binaries can write their own Cargo output but never change another case's
/// executable. Directory-relative opens also reject symlinks in Cargo output.
pub(super) fn programs(target: &Path, destination: &Path, cases: &[Vec<String>]) -> Result {
    let directory = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY;
    let root = open(target, directory, Mode::empty())?;
    let debug = openat(&root, "debug", directory, Mode::empty())?;
    let mut remaining = 256_u64 * 1024 * 1024;
    let mut seen = BTreeSet::new();
    for case in cases {
        let bin = case.get(1).ok_or("missing binary name")?;
        if bin.is_empty()
            || !bin
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return Err("invalid binary name".into());
        }
        if !seen.insert(bin) {
            continue;
        }
        let program = fs::File::from(openat(
            &debug,
            bin.as_str(),
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        let meta = program.metadata()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 || meta.len() > remaining {
            return Err("invalid verified binary".into());
        }
        let mut output = fs::File::create_new(destination.join(bin))?;
        if io::copy(&mut program.take(meta.len()), &mut output)? != meta.len() {
            return Err("incomplete verified binary".into());
        }
        output.set_permissions(fs::Permissions::from_mode(0o555))?;
        output.sync_all()?;
        remaining -= meta.len();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_actual_preparation_markers_reach_the_verifier() -> Result {
        let from = tempfile::tempdir()?;
        let to = tempfile::tempdir()?;
        let state = from.path().join("prepared");
        fs::create_dir(&state)?;
        let key = "f".repeat(64);
        fs::write(state.join(&key), "fingerprint\n")?;
        fs::write(state.join("lock"), "")?;
        fs::write(from.path().join("result.json"), "untrusted")?;
        markers(from.path(), to.path(), "fingerprint")?;
        assert!(to.path().join("prepared").join(&key).is_file());
        assert!(!to.path().join("prepared/lock").exists());
        assert!(!to.path().join("result.json").exists());
        assert!(markers(from.path(), to.path(), "different-fingerprint").is_err());
        fs::remove_file(state.join(&key))?;
        std::os::unix::fs::symlink("../result.json", state.join(&key))?;
        assert!(markers(from.path(), to.path(), "fingerprint").is_err());
        Ok(())
    }

    #[test]
    fn executable_aliases_cannot_enter_the_probe_set() -> Result {
        let from = tempfile::tempdir()?;
        let to = tempfile::tempdir()?;
        fs::create_dir(from.path().join("debug"))?;
        std::os::unix::fs::symlink("/bin/sh", from.path().join("debug/alias"))?;
        let cases = [vec!["invoke".into(), "alias".into()]];
        assert!(programs(from.path(), to.path(), &cases).is_err());
        assert!(!to.path().join("alias").exists());
        Ok(())
    }
}
