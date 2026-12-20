use super::*;
use crate::session_worker::research::{relay, request};
use axum::Json;
use ayni_orchestrator_events::{
    research::{Answer, Query, READ, Relay},
    v1::RepositorySnapshot,
};
use serde_json::{Value, json};

fn input(state: &WorkerState) -> PrepareInput {
    let mut input = command(state);
    let (identity, metadata, mut selection) = decode_command(&input.command_bytes).unwrap();
    selection.repository = Some(RepositorySnapshot {
        repository_id: uuid::Uuid::now_v7().to_string(),
        repository: "https://github.com/example/project.git".into(),
        source_ref: "refs/heads/main".into(),
        commit_sha: "a".repeat(40),
        connection_revision: 1,
        ..Default::default()
    });
    let config = selection.frozen_configuration.as_mut().unwrap();
    config.max_input_tokens = 32_768;
    config.max_total_tokens = config.max_input_tokens + config.max_output_tokens;
    input.command_bytes = encode_command(&identity, &metadata, &selection).unwrap();
    input
}

#[tokio::test]
async fn read_relay_rejects_stale_or_cross_session_results() {
    let state = worker(
        std::path::Path::new(":memory:"),
        "http://127.0.0.1:8080/v1",
        None,
    );
    let query = Query {
        invocation_id: "read1".into(),
        name: READ.into(),
        arguments: "{}".into(),
    };
    let pending = request(&state, "command", "digest", query.clone());
    let exchange = async {
        let poll = |headers, digest: &str, response| {
            relay(
                State(state.clone()),
                headers,
                Json(Relay {
                    command_id: "command".into(),
                    command_digest: digest.into(),
                    response,
                }),
            )
        };
        let output = |id: &str| {
            Some(Answer {
                invocation_id: id.into(),
                output: Some("lines".into()),
            })
        };
        assert!(matches!(
            poll(HeaderMap::new(), "digest", None).await,
            Err(StatusCode::UNAUTHORIZED)
        ));
        assert!(matches!(
            poll(auth(&state), "wrong", None).await,
            Err(StatusCode::CONFLICT)
        ));
        assert!(matches!(
            poll(auth(&state), "digest", output("wrong")).await,
            Err(StatusCode::CONFLICT)
        ));
        assert_eq!(
            poll(auth(&state), "digest", None).await.unwrap().0,
            Some(query)
        );
        assert!(
            poll(auth(&state), "digest", output("read1"))
                .await
                .unwrap()
                .0
                .is_none()
        );
    };
    let (output, ()) = tokio::join!(biased; pending,exchange);
    assert_eq!(output.as_deref(), Some("lines"));
    assert!(state.research.lock().unwrap().is_empty());
}

async fn responses(Json(body): Json<Value>) -> String {
    assert_eq!(body["store"], false);
    assert!(
        body["instructions"]
            .as_str()
            .unwrap()
            .contains("frozen instructions")
    );
    assert!(
        body["instructions"]
            .as_str()
            .unwrap()
            .contains(&"a".repeat(40))
    );
    let input = body["input"].as_array().unwrap();
    assert_eq!(input[0]["content"], "hello");
    let output = if input.len() == 1 {
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 6);
        assert!(tools.iter().all(|tool| tool["name"] != "propose_plan"));
        json!([
            {"type":"reasoning","id":"rs_item","encrypted_content":"opaque_token","summary":[{"text":"private summary"}]},
            {"type":"function_call","name":READ,"call_id":"read1","arguments":json!({"path":"README.md","first_line":1,"last_line":4}).to_string()}
        ])
    } else {
        assert_eq!(
            input[1],
            json!({"type":"reasoning","id":"rs_item","encrypted_content":"opaque_token","summary":[]})
        );
        assert_eq!(input[2]["name"], READ);
        assert_eq!(
            input[3],
            json!({"type":"function_call_output","call_id":"read1","output":"cited lines"})
        );
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 7);
        assert_eq!(tools[6], ayni_orchestrator_providers::engineering_tool());
        let task = json!({
            "key":"usage","objective":"Document help","scope":"CLI","out_of_scope":"Build changes",
            "source_paths":["README.md","src/main.rs"],"acceptance_criteria":["Print help","Review usage copy"],
            "unresolved_inputs":[],"depends_on":[],"repository":"https://github.com/example/project.git",
            "source_ref":"refs/heads/main","execution_limits":"","allowance":{"max_seconds":1200,"max_tokens":10240},
            "engineering":{"read":["README.md","src/main.rs"],"edit":["README.md","src/main.rs"],"create":["src/help.rs"],"delete":[],
            "commands":["cargo-test"],"checks":[{"id":"usage","bin":"project","args":["--help"],"expected_stdout":"usage\n","expect_success":true}],"max_rounds":3},
            "judgment_ids":["copy"]
        });
        let proposal = json!({"content":{"title":"README","objective":"Document","scope":"CLI","out_of_scope":"Build","constraints":[],"unresolved_questions":[],"tasks":[task]},"assumptions":[],"evidence":["README.md:1-4"]});
        json!([{"type":"reasoning"},{"type":"function_call","name":"propose_plan","call_id":"plan1","arguments":proposal.to_string()}])
    };
    json!({"status":"completed","id":"resp-fixture","model":"fixture-model","output":output,
        "usage":{"input_tokens":10,"output_tokens":10,"total_tokens":20}})
    .to_string()
}

#[tokio::test]
#[ignore = "requires loopback networking; run cargo xtask test loopback"]
async fn repository_read_continues_with_encrypted_state_into_terminal_proposal_requires_loopback() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/v1/responses", post(responses)),
        )
        .await
        .unwrap();
    });
    let state = worker(std::path::Path::new(":memory:"), &endpoint, None);
    let input = input(&state);
    let command_digest = digest(&input.command_bytes);
    let prepared = prepare(State(state.clone()), auth(&state), Json(input))
        .await
        .unwrap()
        .0;
    let sending = send(
        State(state.clone()),
        auth(&state),
        Json(sending(&prepared, true, "sending")),
    );
    let authority = async {
        let poll = |response| {
            relay(
                State(state.clone()),
                auth(&state),
                Json(Relay {
                    command_id: prepared.call_id.clone(),
                    command_digest: command_digest.clone(),
                    response,
                }),
            )
        };
        loop {
            if let Some(q) = poll(None).await.unwrap().0 {
                assert_eq!(q.name, READ);
                let _ = poll(Some(Answer {
                    invocation_id: q.invocation_id,
                    output: Some("cited lines".into()),
                }))
                .await
                .unwrap();
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let (sent, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(sending, authority)
    })
    .await
    .unwrap();
    server.abort();
    let result = sent.unwrap().0;
    assert_eq!(result.failure_reason, "");
    let public = serde_json::to_string(&result).unwrap();
    for hidden in ["opaque_token", "private summary", "cited lines"] {
        assert!(!public.contains(hidden));
    }
    let call = result.provider_call.unwrap();
    assert_eq!(call.total_tokens, Some(40));
    assert_eq!(call.tool_invocations[0].name, READ);
    assert_eq!(
        call.tool_invocations[0].output_digest,
        digest(b"cited lines")
    );
    assert_eq!(result.plan_proposal.unwrap().invocation_id, "plan1");
}
