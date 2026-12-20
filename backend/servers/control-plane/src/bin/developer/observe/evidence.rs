use super::{Cli, Error, Result, attempt, v1};
use ayni_orchestrator_events::task_execution::digest;
use serde_json::{Value, json};
use std::{io::Write as _, path::Path};

pub(super) fn check_bytes(run: &v1::TaskAttempt) -> Result<()> {
    if digest(run.patch.as_bytes()) != run.patch_digest {
        return Err(Error::conflict(
            "The retained patch digest does not match its bytes",
        ));
    }
    if let Some(q) = &run.quality {
        if q.runtime_image != run.runtime_image {
            return Err(Error::conflict(
                "The quality result belongs to a different runtime",
            ));
        }
        if (!q.artifact.is_empty() || !q.artifact_digest.is_empty())
            && digest(q.artifact.as_bytes()) != q.artifact_digest
        {
            return Err(Error::conflict(
                "The retained Ayni artifact digest does not match its bytes",
            ));
        }
    }
    Ok(())
}

pub(super) async fn admitted(c: &Cli, run: &v1::TaskAttempt) -> Result<v1::AdmittedTask> {
    let task = c
        .workflow()
        .get_task(v1::GetTaskRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
            task_id: c.state.task.clone(),
        })
        .await?
        .into_inner()
        .task
        .ok_or_else(|| Error::blocked("Admitted task missing"))?;
    if task.id != run.task_id
        || task.workspace_id != c.state.workspace
        || task.project_id != c.state.project
        || task.conversation_id != c.state.conversation
        || (!c.state.plan.is_empty() && c.state.plan != task.plan_id)
    {
        return Err(Error::conflict(
            "Admitted task does not match this selection",
        ));
    }
    Ok(task)
}

async fn evidence(c: &Cli, run: &v1::TaskAttempt) -> Result<Value> {
    let task = admitted(c, run).await?;
    let spec = task
        .specification
        .as_ref()
        .ok_or_else(|| Error::invalid("Admitted task has no specification."))?;
    let acceptance = if spec.engineering.is_none() {
        json!({"accepted":false,"reason":"This plan has no independent verification grant."})
    } else if run.quality.is_none() {
        json!({"accepted":false,"reason":"No managed quality report is available for this attempt."})
    } else {
        let checks = super::candidate::fetch(c, run, spec).await?;
        super::candidate::summary(&checks)
    };
    Ok(
        json!({"task":task,"attempt":run,"acceptance":acceptance,"publicationReceipt":super::signing::receipt(run)?}),
    )
}

// Keep repository contents private. Failed writes never leave a partial patch
// or overwrite an earlier export, even through a symbolic link.
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) async fn show(c: &Cli) -> Result<Value> {
    let run = attempt(c).await?;
    check_bytes(&run)?;
    let output = c.args.get("output");
    let bytes = match c.args.cmd.as_str() {
        "diff" => {
            if run.patch.is_empty() {
                return Err(Error::blocked(
                    "No coding patch is retained for this attempt",
                ));
            }
            if output.is_none() {
                return Ok(
                    json!({"attemptId":run.attempt_id, "sourceCommit":run.source_commit,
                    "patchDigest":run.patch_digest, "patch":run.patch}),
                );
            }
            run.patch.into_bytes()
        }
        "quality" => {
            let quality = run
                .quality
                .ok_or_else(|| Error::blocked("No managed quality result yet"))?;
            if output.is_none() {
                return Ok(
                    json!({"attemptId":run.attempt_id, "qualityDigest":run.quality_digest,
                    "quality":quality}),
                );
            }
            if quality.artifact.is_empty() {
                return Err(Error::blocked(format!(
                    "No Ayni artifact available ({})",
                    quality.state
                )));
            }
            quality.artifact.into_bytes()
        }
        _ => {
            let report = evidence(c, &run).await?;
            if output.is_none() {
                return Ok(report);
            }
            serde_json::to_vec_pretty(&report)?
        }
    };
    let path = output.ok_or_else(|| Error::usage("Specify an output file"))?;
    write_new(Path::new(path), &bytes)?;
    Ok(
        json!({"attemptId":run.attempt_id, "sourceCommit":run.source_commit,
        "output":path, "bytes":bytes.len(), "digest":digest(&bytes)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_exact_bytes_and_never_replaces_evidence() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("change.patch");
        let expected = b"diff --git a/test.rs b/test.rs\n";
        write_new(&path, expected)?;
        assert!(write_new(&path, b"wrong patch").is_err());
        assert_eq!(std::fs::read(path)?, expected);
        Ok(())
    }

    #[test]
    fn corrupt_patch_or_artifact_blocks_export() -> Result<()> {
        let mut run = v1::TaskAttempt {
            patch: "diff\n".into(),
            patch_digest: digest(b"diff\n"),
            quality: Some(v1::TaskQualityOutcome {
                artifact: "{}".into(),
                artifact_digest: digest(b"{}"),
                ..Default::default()
            }),
            ..Default::default()
        };
        check_bytes(&run)?;
        run.patch.push('!');
        assert!(check_bytes(&run).is_err());
        run.patch.pop();
        if let Some(q) = &mut run.quality {
            q.artifact.push('!');
        }
        assert!(check_bytes(&run).is_err());
        Ok(())
    }
}
