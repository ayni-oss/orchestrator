//! Reviewed Rust source operations. The trusted freezer also checks the actual
//! cumulative diff from the immutable base without trusting model declarations.
use super::{FileChange, git, parts, read_file};
use ayni_orchestrator_events::task_execution::{EngineeringGrant, TaskCommand};
use rustix::fs::{AtFlags, unlinkat};
use serde::Deserialize;
use std::{collections::BTreeSet, io, path::Path};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    pub changes: Vec<Change>,
    pub commands: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    operation: String,
    path: String,
    content: String,
}

fn invalid() -> io::Error {
    io::Error::other("candidate exceeds reviewed file or command permissions")
}

/// Read only the reviewed text files and the explicitly authorized new files
/// already present in an earlier candidate.
/// # Errors
/// Rejects missing files, untracked reads, a changed base and oversized input.
pub fn context(root: &Path, command: &TaskCommand) -> io::Result<Vec<FileChange>> {
    let Some(grant) = &command.engineering else {
        return super::selected_context(root, &command.source_commit, &command.source_paths);
    };
    if !grant.validate() {
        return Err(invalid());
    }
    super::protected::grant(root, grant)?;
    let base = git(root, &["ls-tree", "-r", "--name-only", "-z", "HEAD"], None)?;
    let original = base.split(|b| *b == 0).collect::<BTreeSet<_>>();
    if grant
        .create
        .iter()
        .any(|path| original.contains(path.as_bytes()))
        || grant
            .read
            .iter()
            .any(|path| !original.contains(path.as_bytes()))
    {
        return Err(invalid());
    }
    let mut paths = grant.read.clone();
    if command.recovery.is_some() {
        let current = git(root, &["ls-files", "--cached", "-z"], None)?;
        let tracked = current.split(|b| *b == 0).collect::<BTreeSet<_>>();
        paths.retain(|p| !grant.delete.contains(p) || tracked.contains(p.as_bytes()));
        paths.extend(
            grant
                .create
                .iter()
                .filter(|p| tracked.contains(p.as_bytes()))
                .cloned(),
        );
    }
    // Legacy selection treats [] as full-tree authority. Explicit grants never do.
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    super::selected_context(root, &command.source_commit, &paths)
}

/// Apply one bounded set of full-file operations and return the cumulative patch.
/// # Errors
/// Rejects unapproved operations, aliases, symlinks, invalid content and command changes.
pub fn apply(root: &Path, grant: &EngineeringGrant, candidate: Candidate) -> io::Result<String> {
    let (writes, deletes) = checked_changes(root, grant, candidate)?;
    for path in deletes {
        let pieces = parts(&path)?;
        let (leaf, parents) = pieces.split_last().ok_or_else(invalid)?;
        let dir = super::parent(root, parents, false)?;
        unlinkat(&dir, *leaf, AtFlags::empty())?;
    }
    let patch = if writes.is_empty() {
        super::candidate_patch(root)?
    } else {
        super::apply(root, &writes)?
    };
    verify(root, grant)?;
    Ok(patch)
}

fn checked_changes(
    root: &Path,
    grant: &EngineeringGrant,
    candidate: Candidate,
) -> io::Result<(Vec<FileChange>, Vec<String>)> {
    if !grant.validate()
        || grant.commands != candidate.commands
        || !(1..=16).contains(&candidate.changes.len())
        || candidate
            .changes
            .iter()
            .map(|c| c.content.len())
            .sum::<usize>()
            > 32 * 1024
    {
        return Err(invalid());
    }
    let mut seen = BTreeSet::new();
    super::protected::grant(root, grant)?;
    let mut writes = Vec::new();
    let mut deletes = Vec::new();
    for change in candidate.changes {
        if !seen.insert(change.path.clone()) || change.content.contains('\0') {
            return Err(invalid());
        }
        let path = &change.path;
        match change.operation.as_str() {
            "delete" if grant.delete.contains(path) && change.content.is_empty() => {
                // The worker may resume a retained provider response after unlink.
                // The cumulative diff is always checked against the original tree.
                match read_file(root, path, 128 * 1024) {
                    Ok(_) => deletes.push(change.path),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                continue;
            }
            "edit" if grant.edit.contains(path) => {
                read_file(root, path, 128 * 1024)?;
            }
            // A repair may replace an earlier creation. The original tree must
            // still lack this path, as verified below against the final diff.
            "create" if grant.create.contains(path) => {}
            _ => return Err(invalid()),
        }
        writes.push(FileChange {
            path: change.path,
            content: change.content,
        });
    }
    Ok((writes, deletes))
}

/// Verify file type, mode and exact operation against Git's original tree.
/// # Errors
/// Rejects any path or mode outside the reviewed grant.
pub fn verify(root: &Path, grant: &EngineeringGrant) -> io::Result<()> {
    if !grant.validate() {
        return Err(invalid());
    }
    super::protected::grant(root, grant)?;
    let raw = git(
        root,
        &[
            "diff",
            "--raw",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "-z",
            "HEAD",
            "--",
        ],
        None,
    )?;
    let mut fields = raw.split(|b| *b == 0);
    while let Some(header) = fields.next().filter(|v| !v.is_empty()) {
        let header = std::str::from_utf8(header).map_err(|_| invalid())?;
        let path =
            std::str::from_utf8(fields.next().ok_or_else(invalid)?).map_err(|_| invalid())?;
        let entries = header.split_ascii_whitespace().collect::<Vec<_>>();
        let allowed = match entries.as_slice() {
            [":100644", "100644", _, _, "M"] => &grant.edit,
            [":000000", "100644", _, _, "A"] => &grant.create,
            [":100644", "000000", _, _, "D"] => &grant.delete,
            _ => return Err(invalid()),
        };
        if !allowed.iter().any(|p| p == path) {
            return Err(invalid());
        }
        if allowed != &grant.delete && read_file(root, path, 32 * 1024)?.contains('\0') {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::task_execution::{BehaviorProbe, TaskRecoveryCommand};
    use std::{fs, os::unix::fs::symlink};

    fn setup(root: &Path) -> io::Result<TaskCommand> {
        git(root, &["init", "--initial-branch=main"], None)?;
        fs::write(root.join("main.rs"), "before\n")?;
        fs::write(root.join("obsolete.rs"), "old\n")?;
        fs::write(root.join("unchanged.rs"), "read only\n")?;
        symlink("main.rs", root.join("link"))?;
        git(root, &["add", "."], None)?;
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
        let source_commit = String::from_utf8(git(root, &["rev-parse", "HEAD"], None)?)
            .map_err(io::Error::other)?
            .trim()
            .to_owned();
        let grant = EngineeringGrant {
            read: vec![
                "main.rs".into(),
                "obsolete.rs".into(),
                "unchanged.rs".into(),
            ],
            edit: vec!["main.rs".into()],
            create: vec!["tests/new.rs".into()],
            delete: vec!["obsolete.rs".into()],
            commands: vec!["cargo-test".into()],
            checks: vec![BehaviorProbe {
                id: "round".into(),
                bin: "math-validation".into(),
                ..Default::default()
            }],
            max_rounds: 2,
        };
        Ok(TaskCommand {
            source_commit,
            engineering: Some(grant),
            ..Default::default()
        })
    }

    fn candidate() -> Candidate {
        Candidate {
            commands: vec!["cargo-test".into()],
            changes: vec![
                Change {
                    operation: "edit".into(),
                    path: "main.rs".into(),
                    content: "after\n".into(),
                },
                Change {
                    operation: "create".into(),
                    path: "tests/new.rs".into(),
                    content: "test\n".into(),
                },
                Change {
                    operation: "delete".into(),
                    path: "obsolete.rs".into(),
                    content: String::new(),
                },
            ],
        }
    }

    #[test]
    fn create_edit_and_delete_remain_scoped_across_repair() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut command = setup(root)?;
        let grant = command.engineering.as_ref().ok_or_else(invalid)?;
        assert_eq!(context(root, &command)?.len(), 3);
        let patch = apply(root, grant, candidate())?;
        assert!(patch.contains("deleted file mode") && patch.contains("new file mode"));
        assert_eq!(apply(root, grant, candidate())?, patch);
        assert!(!root.join("obsolete.rs").exists());
        git(root, &["add", "."], None)?;
        command.recovery = Some(TaskRecoveryCommand::default());
        let files = context(root, &command)?;
        assert!(files.iter().any(|f| f.path == "tests/new.rs"));
        assert!(!files.iter().any(|f| f.path == "obsolete.rs"));
        fs::write(root.join("unchanged.rs"), "unreviewed")?;
        assert!(verify(root, grant).is_err());
        Ok(())
    }

    #[test]
    fn outside_paths_commands_and_symlink_parents_fail_closed() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let command = setup(root)?;
        let grant = command.engineering.as_ref().ok_or_else(invalid)?;
        let mut attack = candidate();
        attack.changes[0].path = "unchanged.rs".into();
        assert!(apply(root, grant, attack).is_err());
        let mut shell = candidate();
        shell.commands.push("sh".into());
        assert!(apply(root, grant, shell).is_err());
        let outside = tempfile::tempdir()?;
        symlink(outside.path(), root.join("tests"))?;
        assert!(apply(root, grant, candidate()).is_err());
        assert!(!outside.path().join("new.rs").exists());
        Ok(())
    }
}
