//! Runtime acquisition uses the exact inspected commit. Approval covers a single
//! onboarding run, including at most one build and no image replacement.
use super::{Cli, Connections, Error, Result, Runtimes, Value, inspect, json, v1};

pub(super) async fn execute(c: &mut Cli, selector: &str) -> Result<Value> {
    let request = if let Some(saved) = c.pending("StartRepositoryRuntime")? {
        saved
    } else {
        let (mut request, preview) = review(c, selector).await?;
        if !c.approve("repo prepare", &preview)? {
            return c.preview("repo prepare", &preview);
        }
        request.idempotency_key = Cli::key();
        request
    };

    // The server replays the original receipt before looking at mutable settings.
    c.begin("StartRepositoryRuntime", &request)?;
    let receipt = Runtimes::new(c.channel.clone())
        .start_repository_runtime(request.clone())
        .await?
        .into_inner()
        .run
        .ok_or_else(|| Error::invalid("Missing runtime receipt."))?;
    check_receipt(&request, &receipt)?;
    c.state.repository.clone_from(&request.repository_id);
    c.state
        .receipts
        .insert("runtime".into(), receipt.id.clone());
    c.finish("StartRepositoryRuntime")?;
    Ok(json!({
        "repository_id": request.repository_id,
        "run_id":receipt.id,"receipt":receipt.idempotency_key,
        "commit":request.expected_commit_sha,"branch":request.branch,
        "state":receipt.state,"next":"Use repo status to follow preparation through verification and cleanup."
    }))
}

fn check_receipt(
    request: &v1::StartRepositoryRuntimeRequest,
    run: &v1::RepositoryRuntimeRun,
) -> Result<()> {
    // The key appears on the run, not inside the retained public settings.
    let mut expected = request.clone();
    expected.idempotency_key.clear();
    if run.id.is_empty()
        || run.idempotency_key != request.idempotency_key
        || run.settings.as_ref() != Some(&expected)
    {
        return Err(Error::conflict(
            "Runtime receipt differs from the approved request.",
        ));
    }
    Ok(())
}

async fn review(c: &Cli, selector: &str) -> Result<(v1::StartRepositoryRuntimeRequest, Value)> {
    let seconds = c.args.number("seconds", 1800)?;
    if !(1..=86400).contains(&seconds) {
        return Err(Error::usage("Use --seconds between 1 and 86400."));
    }
    let source = inspect::source(c, selector).await?;
    let inspection = inspect::latest(c, &source.repository.id)
        .await?
        .ok_or_else(|| Error::blocked("Run repo inspect for this branch before preparing it."))?;
    let input = checked_inputs(&source, &inspection)?;
    let profile = Runtimes::new(c.channel.clone())
        .get_runtime_profile(v1::GetRuntimeProfileRequest {
            ayni_version: input.ayni_version.clone(),
        })
        .await?
        .into_inner();
    if !profile.enabled {
        return Err(Error::blocked(
            "Runtime preparation is disabled on this deployment.",
        ));
    }
    if profile.ayni_version != input.ayni_version
        || profile.profile_digest.is_empty()
        || profile.trusted_cli_sha256.is_empty()
    {
        return Err(Error::blocked(
            "The deployment has no exact runtime pins for this lock.",
        ));
    }
    let registry = registry(c).await?;
    let signers = inspect::signers(c).await?;
    let signer = choose_signer(&signers, input, c.args.get("signer"))?;
    let build = c.args.flag("build");
    let request = v1::StartRepositoryRuntimeRequest {
        idempotency_key: String::new(),
        repository_id: source.repository.id.clone(),
        expected_connection_revision: source.revision,
        registry_connection_id: registry.id.clone(),
        expected_registry_revision: registry.revision,
        signer_id: signer.id.clone(),
        expected_signer_revision: signer.revision,
        platform: profile.platform,
        branch: source.branch,
        expected_commit_sha: source.commit,
        expected_profile_digest: profile.profile_digest,
        max_seconds: seconds,
        max_builds: u32::from(build),
        allow_build: build,
        allow_replace: false,
    };
    let destination = image_reference(
        &registry.registry_destination,
        &source.repository.full_name,
        &request.platform,
        &input.lock_fingerprint,
    )?;
    let preview = json!({
        "repository":source.repository.full_name,"repository_id":request.repository_id,
        "branch":request.branch,"commit":request.expected_commit_sha,"connection_revision":request.expected_connection_revision,
        "ayni_version":profile.ayni_version,"trusted_cli_sha256":profile.trusted_cli_sha256,
        "profile_digest":request.expected_profile_digest,
        "lock_digest":input.lock_digest,"policy_digest":input.policy_digest,"lock_fingerprint":input.lock_fingerprint,
        "registry_id":registry.id,"registry_revision":registry.revision,"destination":destination,
        "signer_id":signer.id,"key_id":signer.key_id,"public_key":signer.public_key,"signer_revision":signer.revision,
        "platform":request.platform,"development_only":profile.development_only,"executor_image":profile.executor_image,
        "max_seconds":seconds,"max_builds":request.max_builds,"allow_build":build,"allow_replace":false,
        "action":if build {"Run repository code and verify the runtime. If missing, build, sign and publish one image."}
            else {"Run repository checks to verify an existing image. No build or image publication."},
    });
    Ok((request, preview))
}

fn checked_inputs<'a>(
    source: &inspect::Source,
    inspection: &'a v1::RepositoryInspection,
) -> Result<&'a v1::RepositoryInspectionResult> {
    let input = inspect::completed(source, inspection)?;
    if inspect::blocked(input, false) {
        return Err(Error::blocked(
            "Resolve the static inspection findings shown by repo status before preparing.",
        ));
    }
    Ok(input)
}

async fn registry(c: &Cli) -> Result<v1::Connection> {
    let mut connections = Connections::new(c.channel.clone());
    let mut after_id = String::new();
    let mut eligible = Vec::new();
    loop {
        let page = connections
            .list_connections(v1::ListConnectionsRequest {
                after_id: after_id.clone(),
                limit: 100,
            })
            .await?
            .into_inner();
        eligible.extend(page.connections.into_iter().filter(|v| {
            v.provider == "github"
                && v.capability == "container_registry"
                && v.enabled
                && v.status == "ready"
                && v.revision > 0
                && !v.registry_destination.is_empty()
                && c.args.get("registry").is_none_or(|id| id == v.id)
        }));
        if page.next_after_id.is_empty() {
            break;
        }
        if after_id == page.next_after_id {
            return Err(Error::invalid("Connection cursor did not advance."));
        }
        after_id = page.next_after_id;
    }
    match eligible.len() {
        0 => Err(Error::blocked(
            "No matching ready GHCR connection. Configure one or select it with --registry ID.",
        )),
        1 => Ok(eligible.remove(0)),
        _ => Err(Error::usage(format!(
            "Select one --registry ID from {}",
            eligible
                .iter()
                .map(|registry| format!("{} ({})", registry.id, registry.registry_destination))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn choose_signer<'a>(
    signers: &'a [v1::RuntimeSigner],
    input: &v1::RepositoryInspectionResult,
    id: Option<&str>,
) -> Result<&'a v1::RuntimeSigner> {
    let mut matches = signers
        .iter()
        .filter(|s| s.revision > 0 && id.is_none_or(|id| id == s.id) && inspect::trusted(input, s));
    let signer=matches.next().ok_or_else(||Error::blocked(
        "No enabled signer matches the committed key ID and public key. Check repo status and review signer trust."))?;
    if matches.next().is_some() {
        return Err(Error::usage(
            "Multiple trusted signers. Choose --signer ID from repo status.",
        ));
    }
    Ok(signer)
}

fn image_reference(
    registry: &str,
    repository: &str,
    platform: &str,
    fingerprint: &str,
) -> Result<String> {
    let (_, package) = repository
        .split_once('/')
        .ok_or_else(|| Error::invalid("Missing repository package."))?;
    let arch = platform
        .strip_prefix("linux/")
        .ok_or_else(|| Error::blocked("Unsupported runtime platform."))?;
    let hash = fingerprint
        .strip_prefix("sha256:")
        .ok_or_else(|| Error::invalid("Missing Ayni lock fingerprint."))?;
    Ok(format!(
        "{registry}/{}:ayni-{arch}-{hash}",
        package.to_ascii_lowercase()
    ))
}

pub(super) async fn status(c: &Cli, repo_id: &str) -> Result<Value> {
    let mut client = Runtimes::new(c.channel.clone());
    let current = client
        .get_repository_runtime(v1::GetRepositoryRuntimeRequest {
            repository_id: repo_id.into(),
        })
        .await?
        .into_inner();
    let mut value = json!({"preparation_enabled":current.preparation_enabled,
        "development_only":current.development_only});
    if let Some(run) = current.run {
        value["onboarding"] = json!({
            "run_id":run.id,"state":run.state,"reason":run.safe_reason,"commit":run.commit_sha,
            "reviewed_commit":run.settings.as_ref().map(|settings|&settings.expected_commit_sha),
            "preparation_id":run.preparation_id
        });
        if run.preparation_id.is_empty() {
            return Ok(value);
        }
        let op = client
            .get_runtime_preparation(v1::GetRuntimePreparationRequest {
                id: run.preparation_id.clone(),
            })
            .await?
            .into_inner()
            .operation
            .ok_or_else(|| Error::invalid("Missing preparation."))?;
        if op.id != run.preparation_id || op.repository_id != repo_id {
            return Err(Error::conflict("Runtime preparation identity changed."));
        }
        value["preparation"] = progress(&op);
    } else {
        let latest = client
            .list_runtime_preparations(v1::ListRuntimePreparationsRequest {
                repository_id: repo_id.into(),
                limit: 1,
                ..Default::default()
            })
            .await?
            .into_inner()
            .operations;
        if let Some(op) = latest.first() {
            value["preparation"] = progress(op);
        }
    }
    Ok(value)
}

fn progress(op: &v1::RuntimePreparation) -> Value {
    json!({
        "id":op.id,"state":op.state,"stage":op.stage,"reason":op.safe_reason,
        "commit":op.source_commit,"platform":op.platform,"destination":op.registry_destination,
        "builds_started":op.builds_started,"max_builds":op.max_builds,"development_only":op.development_only,
        "content_verified":op.content_verified,"managed_compatible":op.managed_compatible,
        "cleanup_complete":op.cleanup_complete,"image_digest":op.image_digest,
        "candidate_image":op.candidate_image,"lock_digest":op.lock_digest,
    })
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
