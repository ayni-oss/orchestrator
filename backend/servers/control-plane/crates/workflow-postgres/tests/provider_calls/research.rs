use super::*;
use ayni_orchestrator_events::{
    research::{Citation, Query, READ},
    task_execution::digest,
    v1::{PlanProposal, ToolInvocationEvidence},
    workflow::decode_report,
};
use ayni_orchestrator_workflow_postgres::{
    execution::{ExecutionInputs, ReviewedRuntime},
    plans::PlanScope,
    store::{
        connections::SaveGithub,
        repositories::{Connect, ObservedRepository},
        research::{Admission, Request},
    },
};

async fn available(f: &Fixture) -> Result<String, Box<dyn Error + Send + Sync>> {
    let store = &f.store;
    let source = store
        .save_github_connection(SaveGithub {
            key: &key(),
            id: "",
            expected: 0,
            name: "Planning source fixture",
            app_id: "123",
            private_key_pem: "synthetic-not-real-app-key",
        })
        .await?;
    store.finish_github_validation(&source.id, "").await?;
    let connect = key();
    let provider = u64::try_from(uuid::Uuid::new_v4().as_u128() % 1_000_000_000_000)? + 1;
    store
        .begin_repository_connect(Connect {
            key: &connect,
            connection_id: &source.connection_id,
            expected_revision: 1,
            installation_id: 123,
            provider_repository_id: provider,
        })
        .await?;
    let repo = store
        .finish_repository_connect(
            &connect,
            Ok(ObservedRepository {
                provider_repository_id: provider,
                full_name: "fixture/planning".into(),
                default_branch: "main".into(),
                private: true,
            }),
        )
        .await?
        .repository
        .ok_or("no repository")?;
    store
        .set_workspace_repository(&key(), &f.workspace, &repo.id, true)
        .await?;
    Ok(repo.id)
}

async fn propose(f: &Fixture, call: &Call, query: &Query) -> TestResult {
    let (identity, meta, mut report) = decode_report(&call.terminal("completed", Some(500))?)?;
    report
        .provider_call
        .as_mut()
        .ok_or("no evidence")?
        .tool_invocations
        .push(ToolInvocationEvidence {
            invocation_id: query.invocation_id.clone(),
            name: query.name.clone(),
            state: "completed".into(),
            input_digest: digest(query.arguments.as_bytes()),
            output_digest: digest(b"lines"),
        });
    let task = serde_json::json!({
        "key":"usage","objective":"Provide help","scope":"CLI","out_of_scope":"Build changes",
        "source_paths":["README.md","src/main.rs"],"acceptance_criteria":["Print help","Review usage copy"],
        "unresolved_inputs":[],"depends_on":[],"repository":"https://github.com/fixture/planning.git",
        "source_ref":"refs/heads/main","execution_limits":"","allowance":{"max_seconds":1200,"max_tokens":10240},
        "engineering":{"read":["README.md","src/main.rs"],"edit":["README.md","src/main.rs"],"create":["src/help.rs"],"delete":[],
        "commands":["cargo-test"],"checks":[{"id":"usage","bin":"project","args":["--help"],"expected_stdout":"usage\n","expect_success":true}],"max_rounds":3},
        "judgment_ids":["copy"]
    });
    let args = serde_json::json!({"content":{"title":"README","objective":"Document","scope":"CLI","out_of_scope":"Build","constraints":[],"unresolved_questions":[],"tasks":[task]},"assumptions":[],"evidence":["README.md:1-4"]});
    report.plan_proposal = Some(PlanProposal {
        invocation_id: "plan1".into(),
        proposal_json: serde_json::to_vec(&args)?,
    });
    sign_report(&identity, &mut report, &call.seed)?;
    let bytes = encode_report(&identity, &meta, &report)?;
    assert!(f.store.accept_terminal_report(&bytes).await?.accepted);
    assert_eq!(f.state(&call.binding.turn_id).await?, "completed");
    let retained: Vec<u8> = f
        .client
        .query_one(
            "SELECT v.content FROM workflow_plan_proposals p
             JOIN workflow_plan_versions v ON v.id=p.version_id WHERE p.source_turn_id=$1",
            &[&call.binding.turn_id],
        )
        .await?
        .get(0);
    let draft: serde_json::Value = serde_json::from_slice(&retained)?;
    assert_eq!(draft["tasks"][0]["engineering"], task["engineering"]);
    assert_eq!(draft["tasks"][0]["judgment_ids"], task["judgment_ids"]);
    Box::pin(verify_scope(f, &call.binding.turn_id)).await
}

async fn verify_scope(f: &Fixture, turn: &str) -> TestResult {
    let store = &f.store;
    let scope = PlanScope {
        workspace: &f.workspace,
        project: &f.project,
        conversation: &f.conversation,
    };
    let plan: String = f
        .client
        .query_one(
            "SELECT plan_id FROM workflow_plan_proposals WHERE source_turn_id=$1",
            &[&turn],
        )
        .await?
        .get(0);
    let source = store
        .planning_source(scope, &plan)
        .await?
        .ok_or("lost planning snapshot")?;
    assert_eq!(source.commit_sha, "a".repeat(40));
    let initial = store.get_plan_version(scope, &plan, "").await?;
    let mut changed = initial.content.clone();
    changed.tasks[0].source_ref = "refs/heads/another".into();
    assert!(matches!(
        store
            .revise_plan(scope, &key(), &plan, &initial.id, &changed)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));

    let mut revised = initial.content;
    revised.title = "Updated review".into();
    let version = store
        .revise_plan(scope, &key(), &plan, &initial.id, &revised)
        .await?
        .version;
    let approved = store
        .approve_plan(scope, &key(), &plan, &version.id, &version.content_digest)
        .await?;
    let task = &approved.tasks[0].id;
    let mut inputs = ExecutionInputs {
        repository: source.repository,
        source_ref: source.source_ref,
        source_commit: "b".repeat(40),
        lock_digest: digest(b"lock"),
        runtime_image: format!("example/runtime@{}", digest(b"image")),
        max_seconds: 1200,
        max_tokens: 10240,
        upstream_selections: Vec::new(),
    };
    assert!(matches!(
        store
            .prepare_task_execution(scope, &key(), task, &inputs)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    inputs.source_commit = source.commit_sha;
    let foreign = ReviewedRuntime {
        repository_id: key(),
        preparation_id: key(),
    };
    assert!(matches!(
        store
            .prepare_reviewed_task_execution(scope, &key(), task, &inputs, &foreign)
            .await,
        Err(StoreError::TaskExecutionConflict)
    ));
    store
        .set_workspace_repository(&key(), &f.workspace, &source.repository_id, true)
        .await?;
    store
        .associate_repository(&key(), &f.workspace, &f.project, &source.repository_id)
        .await?;
    let attempt = store
        .prepare_task_execution(scope, &key(), task, &inputs)
        .await?;
    assert!(!attempt.attempt_id.is_empty());
    assert_eq!(attempt.inputs, inputs);
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable migrated PostgreSQL with runtime-role URL"]
async fn source_snapshot_survives_queue_and_citations_survive_revocation() -> TestResult {
    let f = Fixture::new().await?;
    let store = &f.store;
    let repository = available(&f).await?;
    let previous = f.send().await?;
    let scope = PlanScope {
        workspace: &f.workspace,
        project: &f.project,
        conversation: &f.conversation,
    };
    let request = Request {
        scope,
        repository_id: &repository,
        branch: "main",
        publication_id: "",
        key: &key(),
        content: "Document usage",
    };
    let Admission::Resolve(target) = store.research_target(request).await? else {
        return Err("unexpected replay".into());
    };
    let mut snapshot = target.snapshot;
    snapshot.commit_sha = "a".repeat(40);
    let admitted = store.send_researched(request, &snapshot, None).await?;
    assert!(matches!(
        store
            .research_target(Request {
                branch: "changed",
                ..request
            })
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    f.cancel(&previous, &key()).await?;
    let call = f.claim(&admitted.turn_id).await?;
    assert_eq!(
        decode_command(&call.bytes)?.2.repository.as_ref(),
        Some(&snapshot)
    );
    assert!(
        store
            .session_authority(&call.request("admit"))
            .await?
            .allowed
    );
    let query = Query {
        invocation_id: "read1".into(),
        name: READ.into(),
        arguments: r#"{"path":"README.md","first_line":1,"last_line":4}"#.into(),
    };
    let citations = vec![Citation {
        invocation_id: query.invocation_id.clone(),
        repository_id: repository.clone(),
        commit_sha: snapshot.commit_sha.clone(),
        path: "README.md".into(),
        first_line: 1,
        last_line: 4,
        digest: digest(b"lines"),
    }];
    for _ in 0..2 {
        store
            .retain_research(&call.binding, &snapshot, &query, "lines", &citations)
            .await?;
    }
    assert!(matches!(
        store
            .retain_research(&call.binding, &snapshot, &query, "changed", &citations)
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    store
        .set_workspace_repository(&key(), &f.workspace, &repository, false)
        .await?;
    assert!(
        store
            .research_repository(&call.binding, &snapshot)
            .await
            .is_err()
    );
    assert!(
        store
            .retain_research(&call.binding, &snapshot, &query, "lines", &citations)
            .await
            .is_err()
    );
    let Admission::Replay(receipt) = store.research_target(request).await? else {
        return Err("no retained receipt".into());
    };
    assert_eq!(receipt.turn_id, admitted.turn_id);
    propose(&f, &call, &query).await?;
    assert_eq!(
        store
            .list_provider_calls(scope.workspace, scope.project, scope.conversation)
            .await?[0]
            .citations,
        citations
    );
    Ok(())
}
