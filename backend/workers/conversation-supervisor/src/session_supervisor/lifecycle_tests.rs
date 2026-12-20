use super::*;

fn configuration(directory: &std::path::Path) -> Configuration {
    Configuration {
        broker_url: "nats://unused:4222".into(),
        username: "unused".into(),
        password: String::new(),
        instance_id: uuid::Uuid::now_v7().to_string(),
        seed: [0; 32],
        ledger_path: directory.join("ledger.sqlite"),
    }
}

#[test]
fn application_decision_retains_cleanup_obligation_across_supervisor_restart() -> RuntimeResult {
    let directory = tempfile::tempdir()?;
    let configuration = configuration(directory.path());
    let command_id = uuid::Uuid::now_v7().to_string();
    let report_id = uuid::Uuid::now_v7().to_string();
    let exact = b"retained app-owned exact command";
    let digest = digest(exact);
    retain_route(&configuration, &command_id, "session-test", &digest, exact)?;
    bind_report(&configuration, &command_id, &report_id)?;
    // This durable mark precedes the main ledger's ACK-floor reconciliation.
    // A crash can therefore never strand the session result after broker ACK.
    mark_decided(&configuration, &report_id)?;
    let reopened = routes(&configuration)?;
    let (decided, retained): (bool, Vec<u8>) = reopened.query_row(
        "SELECT decided,command_bytes FROM session_routes WHERE command_id=?1",
        [&command_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert!(decided);
    assert_eq!(retained, exact);
    assert!(retain_route(&configuration, &command_id, "other-session", &digest, exact).is_err());
    Ok(())
}

#[test]
fn retired_pod_deletion_requires_scope_labels_and_uid() -> RuntimeResult {
    let scope = SessionExecutionScope {
        session_id: uuid::Uuid::now_v7().to_string(),
        generation: 1,
        idle_timeout_seconds: 30,
    };
    let binding = ayni_orchestrator_events::v1::ConversationTurnBinding {
        workspace_id: "workspace".into(),
        project_id: "project".into(),
        conversation_id: "conversation".into(),
        ..Default::default()
    };
    let mut pod = desired_pod(
        &name(&scope)?,
        &scope,
        &binding,
        "fixture-image",
        None,
        false,
    )?;
    assert!(retirement_preconditions(&pod, &scope, &binding).is_err());
    pod.metadata.uid = Some("retained-pod-uid".into());
    let delete = retirement_preconditions(&pod, &scope, &binding)?;
    assert_eq!(
        delete
            .preconditions
            .and_then(|preconditions| preconditions.uid)
            .as_deref(),
        Some("retained-pod-uid")
    );
    let other = ayni_orchestrator_events::v1::ConversationTurnBinding {
        conversation_id: "other".into(),
        ..binding.clone()
    };
    assert!(retirement_preconditions(&pod, &scope, &other).is_err());
    let other_scope = SessionExecutionScope {
        generation: 2,
        ..scope.clone()
    };
    assert!(retirement_preconditions(&pod, &other_scope, &binding).is_err());
    pod.metadata.labels = None;
    assert!(retirement_preconditions(&pod, &scope, &binding).is_err());
    Ok(())
}

#[test]
fn session_resource_name_remains_within_kubernetes_limit() -> RuntimeResult {
    let scope = SessionExecutionScope {
        session_id: uuid::Uuid::now_v7().to_string(),
        generation: u64::MAX,
        idle_timeout_seconds: 30,
    };
    assert!(name(&scope)?.len() <= 63);
    Ok(())
}
