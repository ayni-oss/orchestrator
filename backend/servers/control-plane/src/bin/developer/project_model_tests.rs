use super::super::super::{State, review_digest};
use super::*;

fn args(input: &str) -> Result<Args> {
    Args::parse(input.split_whitespace().map(str::to_owned))
}

fn current() -> AgentConfiguration {
    AgentConfiguration {
        provider: "scripted".into(),
        model: "scripted".into(),
        instructions: "private project instructions".into(),
        workspace_id: "workspace".into(),
        revision_id: "old".into(),
        max_input_tokens: 8192,
        max_output_tokens: 2048,
        max_total_tokens: 10240,
        idle_timeout_seconds: 300,
        ..Default::default()
    }
}

fn ready() -> Connection {
    Connection {
        id: "connection".into(),
        provider: "openai".into(),
        capability: "llm".into(),
        enabled: true,
        active_credential_revision: "private credential metadata".into(),
        revision: 3,
        status: "ready".into(),
        models: vec!["model-A".into()],
        ..Default::default()
    }
}

#[test]
fn discovery_requires_a_validated_connection_and_exact_unambiguous_name() -> Result<()> {
    let candidate = ready();
    assert!(eligible(&candidate));
    for rejected in [
        Connection {
            enabled: false,
            ..ready()
        },
        Connection {
            status: "failed".into(),
            ..ready()
        },
        Connection {
            active_credential_revision: String::new(),
            ..ready()
        },
        Connection {
            capability: "source_control".into(),
            ..ready()
        },
        Connection {
            provider: "other".into(),
            ..ready()
        },
    ] {
        assert!(!eligible(&rejected));
    }
    let candidates = [
        candidate,
        Connection {
            id: "other".into(),
            ..ready()
        },
    ];
    assert!(choose(&candidates, "model-a").is_err());
    assert!(choose(&candidates, "model-A").is_err());
    assert_eq!(choose(&candidates[..1], "model-A")?.id, "connection");
    assert!(args("project model --connection connection").is_ok());
    assert!(args("project model --approve stale").is_err());
    assert!(args("project model --input-tokens 500").is_err());
    Ok(())
}

#[test]
fn updates_keep_instructions_and_idle_timeout_and_check_planning_bounds() -> Result<()> {
    let old = current();
    let command = args("project model model-A --input-tokens 32768 --output-tokens 4096")?;
    let next = proposed(&command, &old, "model-A", &ready())?;
    assert_eq!(next.max_total_tokens, 36_864);
    assert_eq!(next.provider, "openai");
    assert_eq!(next.instructions, old.instructions);
    assert_eq!(next.idle_timeout_seconds, old.idle_timeout_seconds);
    assert_eq!(next.workspace_id, old.workspace_id);
    assert!(next.revision_id.is_empty());
    for flags in [
        "--input-tokens 0",
        "--input-tokens 1000001",
        "--output-tokens 15",
        "--output-tokens 100001",
        "--total-tokens 10239",
        "--total-tokens 1100001",
        "--input-tokens wrong",
    ] {
        let invalid = args(&format!("project model model-A {flags}"))?;
        assert!(proposed(&invalid, &old, "model-A", &ready()).is_err());
    }
    Ok(())
}

#[test]
fn preview_binds_both_revisions_without_exposing_private_fields() -> Result<()> {
    let state = State::default();
    let old = current();
    let conn = ready();
    let next = proposed(&args("project model model-A")?, &old, "model-A", &conn)?;
    let preview = review("project", &old, &next, &conn);
    assert!(!preview.to_string().contains("private"));
    let digest = |v: &Value| review_digest(ACTION, &state, v);
    let initial = digest(&preview)?;
    assert_eq!(initial, digest(&review("project", &old, &next, &conn))?);
    let changed = AgentConfiguration {
        revision_id: "other".into(),
        ..old.clone()
    };
    assert_ne!(initial, digest(&review("project", &changed, &next, &conn))?);
    let rotated = Connection {
        revision: 4,
        ..ready()
    };
    assert_ne!(initial, digest(&review("project", &old, &next, &rotated))?);
    let higher = AgentConfiguration {
        max_total_tokens: 12000,
        ..next
    };
    assert_ne!(initial, digest(&review("project", &old, &higher, &conn))?);
    Ok(())
}

#[tokio::test]
async fn pending_update_retains_the_key_and_cannot_switch_projects() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("session.json");
    let mut c = Cli {
        args: args("project model model-A --approve reviewed")?,
        channel: tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
        path: path.clone(),
        state: State::default(),
    };
    c.state.select_project("workspace", "project");
    let update = Update {
        idempotency_key: Cli::key(),
        expected_revision_id: "old".into(),
        project_id: "project".into(),
        configuration: Some(proposed(&c.args, &current(), "model-A", &ready())?),
    };
    c.begin(METHOD, &update)?;
    c.state = State::load(&path)?;
    c.args = args("resume --json")?;
    c.state.prepare(&mut c.args)?;
    assert_eq!(c.pending::<Update>(METHOD)?, Some(update.clone()));
    assert_eq!(c.args.cmd, ACTION);
    c.state.select_project("workspace", "other");
    assert_eq!(execute(&mut c).await.err().map(|e| e.code), Some(4));
    assert_eq!(c.pending::<Update>(METHOD)?, Some(update));
    Ok(())
}
