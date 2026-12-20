use super::{Worker, ledger::Ledger};
use ayni_orchestrator_conversation_supervisor::task_files::{self, FileChange};
use ayni_orchestrator_events::task_execution::{TaskCommand, TaskOutcome, WorkerRequest, digest};
use ayni_orchestrator_providers::{
    coding,
    responses::{ResponseEvidence, ResponsesClient},
};
use std::{env, fs, time::Duration};
fn failure(reason: &str) -> TaskOutcome {
    TaskOutcome {
        state: if reason == "provider_uncertain" {
            "uncertain"
        } else {
            "failed"
        }
        .into(),
        safe_reason: reason.into(),
        ..Default::default()
    }
}
pub async fn execute(worker: &Worker, command: &TaskCommand, ledger: &mut Ledger) -> TaskOutcome {
    match execute_inner(worker, command, ledger).await {
        Ok(v) => v,
        Err(reason) => failure(reason),
    }
}
async fn execute_inner(
    worker: &Worker,
    c: &TaskCommand,
    ledger: &mut Ledger,
) -> std::result::Result<TaskOutcome, &'static str> {
    let state = ledger.state().map_err(|_| "execution_interrupted")?;
    if state == "sending" {
        return Err("provider_uncertain");
    }
    if !c.provider_supported() {
        return Err("provider_disabled");
    }
    if c.provider == "scripted" {
        return execute_fixture(worker, c).await;
    }
    if !matches!(c.provider.as_str(), "openai" | "anthropic")
        || env::var(if c.provider == "anthropic" {
            "ORCHESTRATOR_ANTHROPIC_ENABLED"
        } else {
            "ORCHESTRATOR_OPENAI_ENABLED"
        })
        .as_deref()
            != Ok("true")
    {
        return Err("provider_disabled");
    }
    // Environment lifecycle doctor requires an external engine. Actual Ayni
    // runtime verification happens only in the credential-free quality stages.
    let evidence = if let Some(e) = ledger.response().map_err(|_| "execution_interrupted")? {
        e
    } else {
        call(worker, c, ledger).await?
    };
    if evidence.model != c.model {
        return Err("provider_output_invalid");
    }
    if evidence
        .usage
        .total_tokens
        .is_some_and(|v| v > u64::from(c.max_tokens))
    {
        return Err("execution_limit");
    }
    if evidence.failure_reason.is_empty()
        && evidence.tool_calls.len() == 1
        && evidence.tool_calls[0].name == "request_task_recovery"
    {
        let advice: ayni_orchestrator_events::task_execution::TaskRecoveryAdvice =
            serde_json::from_str(&evidence.tool_calls[0].arguments)
                .map_err(|_| "provider_output_invalid")?;
        if !advice.validate() {
            return Err("provider_output_invalid");
        }
        return Ok(TaskOutcome {
            state: "failed".into(),
            safe_reason: "worker_question".into(),
            request_digest: ledger
                .request_digest()
                .map_err(|_| "execution_interrupted")?,
            response_id: evidence.response_id,
            input_tokens: evidence.usage.input_tokens,
            output_tokens: evidence.usage.output_tokens,
            total_tokens: evidence.usage.total_tokens,
            recovery_advice: Some(advice),
            ..Default::default()
        });
    }
    let patch = apply_response(worker, c, &evidence)?;
    Ok(TaskOutcome {
        state: "completed".into(),
        patch,
        request_digest: ledger
            .request_digest()
            .map_err(|_| "execution_interrupted")?,
        response_id: evidence.response_id,
        input_tokens: evidence.usage.input_tokens,
        output_tokens: evidence.usage.output_tokens,
        total_tokens: evidence.usage.total_tokens,
        safe_reason: String::new(),
        recovery_advice: None,
    })
}
fn apply_response(
    worker: &Worker,
    c: &TaskCommand,
    evidence: &ResponseEvidence,
) -> std::result::Result<String, &'static str> {
    if let Some(grant) = &c.engineering {
        let [call] = evidence.tool_calls.as_slice() else {
            return Err("provider_output_invalid");
        };
        if !evidence.failure_reason.is_empty()
            || call.name != "submit_candidate"
            || call.arguments.len() > 64 * 1024
        {
            return Err("provider_output_invalid");
        }
        let candidate =
            serde_json::from_str(&call.arguments).map_err(|_| "provider_output_invalid")?;
        return task_files::engineering::apply(&worker.source, grant, candidate)
            .map_err(|_| "provider_output_invalid");
    }
    let changes: Vec<FileChange> = serde_json::from_value(coding::changes(evidence)?)
        .map_err(|_| "provider_output_invalid")?;
    task_files::apply_scoped(&worker.source, &changes, &c.source_paths)
        .map_err(|_| "provider_output_invalid")
}
async fn execute_fixture(
    worker: &Worker,
    c: &TaskCommand,
) -> std::result::Result<TaskOutcome, &'static str> {
    if env::var("ORCHESTRATOR_TASK_FIXTURE_ENABLED").as_deref() != Ok("true") {
        return Err("provider_disabled");
    }
    // The deterministic case still runs actual managed checks and independent probes.
    if c.engineering.is_some() {
        return scripted_round(worker, c);
    }
    // Only explicit deterministic acceptance uses this branch; it claims no Ayni compatibility.
    if c.objective == "Task self-development fixture" {
        if c.source_paths.len() != 1 {
            return Err("source_invalid");
        }
        let mut files =
            task_files::selected_context(&worker.source, &c.source_commit, &c.source_paths)
                .map_err(|_| "source_context_limit")?;
        let file = files.first_mut().ok_or("source_invalid")?;
        file.content
            .push_str("\n<!-- Verified through isolated Orchestrator task execution. -->\n");
        let patch = task_files::apply_scoped(&worker.source, &files, &c.source_paths)
            .map_err(|_| "source_invalid")?;
        return Ok(TaskOutcome {
            state: "completed".into(),
            patch,
            ..Default::default()
        });
    }
    if c.objective == "Task publication no-op fixture" {
        return Ok(TaskOutcome {
            state: "completed".into(),
            ..Default::default()
        });
    }
    let patch = task_files::apply_scoped(
        &worker.source,
        &[match &c.recovery {
            Some(recovery) => {
                if c.objective == "Task quality failure fixture"
                    && recovery.action == "repair_quality"
                {
                    FileChange {
                        path: "src/lib.rs".into(),
                        content: "#[test]\nfn repaired_quality() { assert_eq!(1, 1); }\n".into(),
                    }
                } else {
                    FileChange {
                        path: "task-recovery-result.txt".into(),
                        content: format!(
                            "Continued from {} with saved patch {}.\n",
                            recovery.parent_attempt_id, recovery.seed_patch_digest
                        ),
                    }
                }
            }
            None if matches!(
                c.objective.as_str(),
                "Task quality failure fixture" | "Task recovery fault fixture"
            ) =>
            {
                FileChange {
                    path: "src/lib.rs".into(),
                    content: "#[test]\nfn fails_quality() { assert_eq!(1, 2); }\n".into(),
                }
            }
            None => FileChange {
                path: "task-result.txt".into(),
                content: "Task execution fixture completed.\n".into(),
            },
        }],
        &c.source_paths,
    )
    .map_err(|_| "source_invalid")?;
    if c.objective == "Task cancellation fixture"
        || (c.objective == "Task recovery fault fixture" && c.recovery.is_some())
    {
        tokio::time::sleep(Duration::from_secs(120)).await;
    }
    Ok(TaskOutcome {
        state: "completed".into(),
        patch,
        ..Default::default()
    })
}

pub fn scripted_round(
    worker: &Worker,
    c: &TaskCommand,
) -> std::result::Result<TaskOutcome, &'static str> {
    if c.objective == "Produce the deterministic fixture file" {
        return publication_fixture(worker, c);
    }
    if c.objective != "Task ceil-div verification fixture" {
        return Err("source_invalid");
    }
    let grant = c.engineering.as_ref().ok_or("source_invalid")?;
    let files =
        task_files::engineering::context(&worker.source, c).map_err(|_| "source_invalid")?;
    let source = files
        .iter()
        .find(|f| f.path == "src/main.rs")
        .ok_or("source_invalid")?;
    let content = fixture_source(&source.content, c.recovery.is_some())?;
    let test = r#"#[test]
fn divides_evenly() -> std::io::Result<()> {
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_math-validation"))
        .args(["ceil-div", "6", "3"])
        .output()?;
    assert!(result.status.success());
    assert_eq!(result.stdout, b"2\n");
    Ok(())
}
"#;
    let arguments = serde_json::json!({
        "commands":grant.commands,
        "changes":[{"operation":"edit","path":"src/main.rs","content":content},
            {"operation":"create","path":"tests/ceil_div.rs","content":test}]
    });
    scripted_candidate(worker, c, &arguments)
}

fn publication_fixture(
    worker: &Worker,
    c: &TaskCommand,
) -> std::result::Result<TaskOutcome, &'static str> {
    use ayni_orchestrator_events::task_execution::SCRIPTED_PUBLICATION_GRANT;
    let reviewed =
        serde_json::from_str(SCRIPTED_PUBLICATION_GRANT).map_err(|_| "source_invalid")?;
    if c.repository != "https://github.com/fixture/repo.git"
        || c.recovery.is_some()
        || c.engineering.as_ref() != Some(&reviewed)
    {
        return Err("source_invalid");
    }
    task_files::engineering::context(&worker.source, c).map_err(|_| "source_invalid")?;
    scripted_candidate(
        worker,
        c,
        &serde_json::json!({
            "commands": [],
            "changes": [{
                "operation": "create",
                "path": "task-result.txt",
                "content": "Task execution fixture completed.\n"
            }]
        }),
    )
}

fn scripted_candidate(
    worker: &Worker,
    c: &TaskCommand,
    arguments: &serde_json::Value,
) -> std::result::Result<TaskOutcome, &'static str> {
    let response = ResponseEvidence {
        model: "scripted".into(),
        response_id: "fixture".into(),
        continuation: Vec::new(),
        content: String::new(),
        failure_reason: String::new(),
        usage: ayni_orchestrator_providers::responses::TokenUsage::default(),
        tool_calls: vec![ayni_orchestrator_providers::responses::FunctionCall {
            call_id: "scripted".into(),
            name: "submit_candidate".into(),
            arguments: arguments.to_string(),
        }],
    };
    let patch = apply_response(worker, c, &response)?;
    Ok(TaskOutcome {
        state: "completed".into(),
        patch,
        input_tokens: Some(0),
        output_tokens: Some(0),
        total_tokens: Some(0),
        ..Default::default()
    })
}

fn fixture_source(source: &str, repair: bool) -> std::result::Result<String, &'static str> {
    if repair {
        if !source.contains("Ok((a / b).to_string())") {
            return Err("source_invalid");
        }
        return Ok(source.replacen(
            "Ok((a / b).to_string())",
            "Ok(a.div_ceil(b).to_string())",
            1,
        ));
    }
    let anchor = "match command.as_str() {";
    if !source.contains(anchor) || source.contains("\"ceil-div\"") {
        return Err("source_invalid");
    }
    let mut source = source.replacen(
        anchor,
        &format!("{anchor}\n        \"ceil-div\" => ceil_div(arguments),"),
        1,
    );
    source.push_str(
        r"
fn ceil_div(mut arguments: impl Iterator<Item = String>) -> Result<String, String> {
    let a = arguments.next().ok_or_else(usage)?.parse::<u64>().map_err(|_| usage())?;
    let b = arguments.next().ok_or_else(usage)?.parse::<u64>().map_err(|_| usage())?;
    if b == 0 || arguments.next().is_some() {
        return Err(usage());
    }
    Ok((a / b).to_string())
}
",
    );
    Ok(source)
}

async fn call(
    worker: &Worker,
    c: &TaskCommand,
    ledger: &mut Ledger,
) -> std::result::Result<ResponseEvidence, &'static str> {
    let files =
        task_files::engineering::context(&worker.source, c).map_err(|_| "source_context_limit")?;
    let request = coding::prepare(
        &c.model,
        &c.instructions,
        &c.coding_context(&files),
        c.max_input_tokens,
        c.max_output_tokens,
        u64::from(c.max_tokens),
    )
    .map_err(|_| "source_context_limit")?;
    if !c.provider_credential_revision.is_empty() {
        ledger
            .sending(&request.bytes)
            .map_err(|_| "provider_uncertain")?;
        let response = worker
            .http
            .post(format!("{}/provider", worker.url))
            .bearer_auth(&worker.token)
            .header("x-task-pod-uid", &worker.uid)
            .header("x-task-request-digest", digest(&request.bytes))
            .timeout(Duration::from_secs(u64::from(c.max_seconds)))
            .json(&files)
            .send()
            .await
            .map_err(|_| "provider_uncertain")?
            .error_for_status()
            .map_err(|_| "provider_uncertain")?;
        let evidence: ResponseEvidence = response.json().await.map_err(|_| "provider_uncertain")?;
        ledger
            .retain_response(&evidence)
            .map_err(|_| "provider_uncertain")?;
        return Ok(evidence);
    }
    let key = fs::read_to_string(
        env::var(if c.provider == "anthropic" {
            "ORCHESTRATOR_ANTHROPIC_KEY_PATH"
        } else {
            "ORCHESTRATOR_OPENAI_KEY_PATH"
        })
        .map_err(|_| "provider_disabled")?,
    )
    .map_err(|_| "provider_disabled")?;
    let endpoint = if c.provider == "anthropic" {
        env::var("ANTHROPIC_BASE_URL").unwrap_or_else(|_| "https://api.anthropic.com/v1".into())
    } else {
        env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "https://api.openai.com/v1".into())
    };
    let client = ResponsesClient::for_provider(&c.provider, key.trim(), &endpoint)
        .map_err(|_| "provider_disabled")?;
    ledger
        .sending(&request.bytes)
        .map_err(|_| "provider_uncertain")?;
    let permit = worker
        .call(&WorkerRequest::Sending {
            request_digest: digest(&request.bytes),
        })
        .await
        .map_err(|_| "provider_uncertain")?;
    if !permit.authorized {
        return Err("provider_uncertain");
    }
    let evidence = tokio::time::timeout(
        Duration::from_secs(u64::from(c.max_seconds)),
        client.send(&c.attempt_id, &request.bytes),
    )
    .await
    .map_err(|_| "provider_uncertain")?
    .map_err(|_| "provider_uncertain")?;
    ledger
        .retain_response(&evidence)
        .map_err(|_| "provider_uncertain")?;
    Ok(evidence)
}
