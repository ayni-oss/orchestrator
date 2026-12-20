//! Resolve one exact branch head and inspect its committed Ayni inputs without running code.
use super::{Catalog, Cli, Connections, Error, Result, Runtimes, Value, json, resolve, v1};
use ayni_orchestrator_events::task_publication::{base_branch, oid};

pub(super) struct Source {
    pub repository: v1::Repository,
    pub revision: u64,
    pub branch: String,
    pub commit: String,
}

pub(super) async fn source(c: &Cli, selector: &str) -> Result<Source> {
    let repository = resolve(c, selector).await?;
    let connection = Connections::new(c.channel.clone())
        .get_connection(v1::GetConnectionRequest {
            connection_id: repository.connection_id.clone(),
        })
        .await?
        .into_inner()
        .connection
        .ok_or_else(|| Error::invalid("Missing source connection."))?;
    if !connection.enabled || connection.status != "ready" || connection.revision == 0 {
        return Err(Error::blocked(
            "Check the GitHub connection before inspecting a branch.",
        ));
    }
    let base = c.args.get("base").unwrap_or_default();
    let branch = base.strip_prefix("refs/heads/").unwrap_or(base);
    if !base.is_empty() && base_branch(&format!("refs/heads/{branch}")).is_none() {
        return Err(Error::usage("Use a branch name with --base."));
    }
    let head = Catalog::new(c.channel.clone())
        .resolve_repository_default_commit(v1::ResolveRepositoryDefaultCommitRequest {
            repository_id: repository.id.clone(),
            expected_connection_revision: connection.revision,
            branch: branch.into(),
        })
        .await?
        .into_inner();
    if !head.safe_reason.is_empty() {
        return Err(Error::blocked(format!(
            "GitHub could not resolve the branch ({})",
            head.safe_reason
        )));
    }
    if !oid(&head.commit_sha)
        || head.default_branch.is_empty()
        || (!branch.is_empty() && head.default_branch != branch)
    {
        return Err(Error::invalid("Unexpected repository branch or commit."));
    }
    Ok(Source {
        repository,
        revision: connection.revision,
        branch: head.default_branch,
        commit: head.commit_sha,
    })
}

pub(super) async fn execute(c: &mut Cli, selector: &str) -> Result<Value> {
    let request = if let Some(saved) = c.pending("InspectRepository")? {
        saved
    } else {
        let target = source(c, selector).await?;
        v1::InspectRepositoryRequest {
            idempotency_key: Cli::key(),
            repository_id: target.repository.id,
            expected_connection_revision: target.revision,
            commit_sha: target.commit,
        }
    };
    c.begin("InspectRepository", &request)?;
    let inspection = Catalog::new(c.channel.clone())
        .inspect_repository(request.clone())
        .await?
        .into_inner()
        .inspection
        .ok_or_else(|| Error::invalid("Missing inspection receipt."))?;
    if inspection.repository_id != request.repository_id
        || inspection.commit_sha != request.commit_sha
        || inspection.idempotency_key != request.idempotency_key
    {
        return Err(Error::conflict(
            "Inspection receipt does not match the selected source.",
        ));
    }
    c.state.repository.clone_from(&request.repository_id);
    c.state
        .receipts
        .insert("inspection".into(), inspection.id.clone());
    c.finish("InspectRepository")?;
    report(c, &inspection).await
}

pub(super) async fn latest(c: &Cli, repo_id: &str) -> Result<Option<v1::RepositoryInspection>> {
    Ok(Catalog::new(c.channel.clone())
        .list_repository_inspections(v1::ListRepositoryInspectionsRequest {
            repository_id: repo_id.into(),
            limit: 1,
            after_id: String::new(),
        })
        .await?
        .into_inner()
        .inspections
        .into_iter()
        .next())
}

pub(super) async fn signers(c: &Cli) -> Result<Vec<v1::RuntimeSigner>> {
    let mut client = Runtimes::new(c.channel.clone());
    let mut signers = Vec::new();
    let mut after_id = String::new();
    loop {
        let page = client
            .list_runtime_signers(v1::ListRuntimeSignersRequest {
                after_id: after_id.clone(),
                limit: 100,
            })
            .await?
            .into_inner();
        signers.extend(page.signers.into_iter().filter(|s| s.enabled));
        if page.next_after_id.is_empty() {
            return Ok(signers);
        }
        if after_id == page.next_after_id {
            return Err(Error::invalid("Signer cursor did not advance."));
        }
        after_id = page.next_after_id;
    }
}

pub(super) fn trusted(input: &v1::RepositoryInspectionResult, signer: &v1::RuntimeSigner) -> bool {
    signer.enabled
        && !signer.public_key.is_empty()
        && input.trusted_public_keys.get(&signer.key_id) == Some(&signer.public_key)
}

pub(super) fn completed<'a>(
    source: &Source,
    inspection: &'a v1::RepositoryInspection,
) -> Result<&'a v1::RepositoryInspectionResult> {
    if inspection.repository_id != source.repository.id
        || inspection.commit_sha != source.commit
        || inspection.connection_revision != source.revision
        || inspection.state != "completed"
    {
        return Err(Error::blocked(
            "The latest inspection does not cover this branch head and source connection. Run repo inspect again with the same --base.",
        ));
    }
    inspection.result.as_ref().ok_or_else(|| {
        Error::blocked("Missing inspection inputs. Run repo inspect again with the same --base.")
    })
}

pub(super) fn blocked(input: &v1::RepositoryInspectionResult, upgrading: bool) -> bool {
    input.lock_digest.is_empty()
        || input.policy_digest.is_empty()
        || input.lock_fingerprint.is_empty()
        || input
            .findings
            .iter()
            .any(|issue| match issue.code.as_str() {
                "adapter_discovery_pending" | "runtime_verification_pending" => false,
                "ayni_version_unsupported" => !upgrading,
                _ => true,
            })
}

fn signer_report(input: &v1::RepositoryInspectionResult, signers: &[v1::RuntimeSigner]) -> Value {
    let warning = if signers.is_empty() {
        Some("Configure an enabled runtime signer.")
    } else if signers.iter().any(|signer| trusted(input, signer)) {
        None
    } else {
        Some(
            "No enabled signer matches both key ID and public key. Review the trust entry and regenerate the lock before preparing.",
        )
    };
    let available: Vec<_> = signers
        .iter()
        .map(|s| {
            json!({
                "id":s.id,"key_id":s.key_id,"trusted":trusted(input,s)
            })
        })
        .collect();
    json!({"trusted_key_ids":input.trust_key_ids,"enabled_signers":available,"warning":warning})
}

pub(super) async fn report(c: &Cli, inspection: &v1::RepositoryInspection) -> Result<Value> {
    let mut value = json!({
        "repository_id":inspection.repository_id,"inspection_id":inspection.id,
        "commit":inspection.commit_sha,"state":inspection.state,"reason":inspection.safe_reason,
        "static_only":true,
    });
    if let Some(input) = &inspection.result {
        value["ayni"] = json!({
            "version":input.ayni_version,"policy_digest":input.policy_digest,"lock_digest":input.lock_digest,
            "lock_fingerprint":input.lock_fingerprint,"findings":input.findings,
            "trust":signer_report(input,&signers(c).await?)
        });
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_trust_requires_public_key_and_key_id_and_reports_only_public_fields() {
        let mut input = v1::RepositoryInspectionResult::default();
        input
            .trusted_public_keys
            .insert("one".into(), "public".into());
        let mut signer = v1::RuntimeSigner {
            enabled: true,
            key_id: "one".into(),
            public_key: "other".into(),
            secret_uid: "hidden".into(),
            ..Default::default()
        };
        assert!(!trusted(&input, &signer));
        let report = signer_report(&input, std::slice::from_ref(&signer));
        assert!(report["warning"].is_string());
        assert!(!report.to_string().contains("hidden"));
        signer.public_key = "public".into();
        assert!(trusted(&input, &signer));
        signer.key_id = "two".into();
        assert!(!trusted(&input, &signer));
    }
}
