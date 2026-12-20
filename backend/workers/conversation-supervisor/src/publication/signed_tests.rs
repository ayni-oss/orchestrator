//! Exercise actual local Git transport and the complete HTTP exchange. The
//! fixture has no external listeners, installation credentials or personal keys.
use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use ayni_orchestrator_events::{
    task_execution::digest,
    task_publication::{AppBinding, PublicationWorkerResponse},
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Fixture {
    run: PublicationRun,
    tree: String,
    sha: String,
    payload: String,
    events: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn record(&self, event: &str) {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(event.into());
    }
    fn recorded(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
    fn commit(&self) -> Value {
        let c = &self.run.command;
        json!({"sha":self.sha,"parents":[{"sha":c.source_commit}],"tree":{"sha":self.tree},
             "message":c.commit_message,"author":{"name":c.author_name,"email":c.author_email},
             "verification":{"verified":true,"reason":"valid","signature":"fixture","payload":self.payload}})
    }
}

async fn worker_request(
    State(f): State<Fixture>,
    Json(request): Json<Request>,
) -> Json<PublicationWorkerResponse> {
    let mut response = PublicationWorkerResponse {
        authorized: true,
        ..Default::default()
    };
    match request {
        Request::BeginSigning { tree_sha } if tree_sha == f.tree => f.record("sign"),
        Request::Verified {
            tree_sha,
            commit_sha,
            bot_login,
            bot_user_id,
        } if tree_sha == f.tree
            && commit_sha == f.sha
            && bot_login == "ship[bot]"
            && bot_user_id == "42" =>
        {
            f.record("retain");
            response.run = Some(PublicationRun {
                state: "prepared".into(),
                tree_sha,
                commit_sha,
                ..f.run
            });
        }
        Request::BeginCreate => f.record("permit"),
        Request::Input => {
            f.record("input");
            response.command = Some(f.run.command);
        }
        Request::Report { outcome } => f.record(&outcome.state),
        _ => response.authorized = false,
    }
    Json(response)
}

fn app(f: Fixture) -> Router {
    Router::new()
        .route("/v1/publication-worker/{id}/{generation}",post(worker_request))
        .route("/repos/fixture/repo/git/trees",post(|State(f):State<Fixture>,Json(body):Json<Value>|async move{
            assert_eq!(body["tree"][0]["content"],"accepted\n");
            f.record("tree");
            Json(json!({"sha":f.tree}))
        }))
        .route("/repos/fixture/repo/git/commits",post(|State(f):State<Fixture>,Json(body):Json<Value>|async move{
            let command=&f.run.command;
            assert_eq!(body,json!({"tree":f.tree,"parents":[command.source_commit],"message":command.commit_message}));
            f.record("commit");
            Json(json!({"sha":f.sha}))
        }))
        .route("/repos/fixture/repo/git/commits/{sha}",get(|State(f):State<Fixture>|async move{
            f.record("verification");
            Json(f.commit())
        }))
        .route("/repos/fixture/repo/commits/{sha}",get(|State(f):State<Fixture>|async move{
            f.record("author");
            Json(json!({"sha":f.sha,"author":{"login":"ship[bot]","type":"Bot","id":42}}))
        }))
        .route("/repos/fixture/repo/pulls",get(|State(f):State<Fixture>|async move{
            let observed=f.recorded().iter().any(|e|e=="draft request");
            f.record("lookup");
            if !observed{return Json(json!([]))}
            let c=&f.run.command;
            Json(json!([{"number":7,"html_url":"https://github.com/fixture/repo/pull/7",
                "state":"open","draft":true,"body":c.body,
                "head":{"ref":c.branch,"sha":f.sha,"repo":{"full_name":"fixture/repo"}},
                "base":{"ref":"main","sha":c.source_commit,"repo":{"full_name":"fixture/repo"}}}]))
        }).post(|State(f):State<Fixture>|async move{
            f.record("draft request");
            StatusCode::BAD_GATEWAY
        }))
        .with_state(f)
}

#[tokio::test]
#[ignore = "requires loopback networking; run cargo xtask test loopback"]
async fn signed_ref_and_lost_draft_response_reconcile_once_requires_loopback() -> Result {
    let root = tempfile::tempdir()?;
    let upstream = tempfile::tempdir()?;
    let (_daemon, port) = git::tests::daemon(upstream.path()).await?;
    let (mut conf, mut command, pack) = git::tests::fixture(root.path())?;
    // Exercise the isolated git:// transport directly with synthetic App metadata.
    let bot = AppBinding {
        workspace_id: String::new(),
        catalog_repository_id: String::new(),
        repository: conf.repository.clone(),
        bot_login: "ship[bot]".into(),
        bot_user_id: "42".into(),
    };
    conf.remote = format!("git://127.0.0.1:{port}/repo.git");
    conf.app = Some(bot.clone());
    command.app = conf.app.clone();
    command.title = "feat(tasks): accept patch".into();
    command.author_name = bot.bot_login.clone();
    command.author_email = bot.email();
    command.commit_message = command.signed_message();
    command.patch_digest = digest(command.patch.as_bytes());
    command.repository = conf.repository.clone();
    command.branch = "task/fixture".into();
    command.base_branch = "main".into();
    command.body = format!("<!-- ayni-publication:{} -->", command.publication_id);
    command.deadline_seconds = i64::MAX;
    let prepared = git::prepare(&conf, &command, &pack).await?;
    let headers = format!(
        "tree {}\nparent {}\nauthor {} <{}> 1700000000 +0000\ncommitter GitHub <noreply@github.com> 1700000000 +0000",
        prepared.tree,
        command.source_commit,
        bot.bot_login,
        bot.email()
    );
    let payload = format!("{headers}\n\n{}", command.commit_message);
    let signed = format!("{headers}\ngpgsig fixture\n\n{}", command.commit_message);
    let hash = git::git(
        &prepared.root,
        &["hash-object", "-t", "commit", "--stdin"],
        Some(signed.as_bytes()),
    )
    .await?;
    let sha = std::str::from_utf8(&hash)?.trim().to_owned();
    let run = PublicationRun {
        command,
        state: "claimed".into(),
        generation: 1,
        pod_uid: "fixture".into(),
        lease_seconds: 60,
        commit_sha: String::new(),
        tree_sha: String::new(),
        outcome: None,
    };
    let f = Fixture {
        run: run.clone(),
        sha: sha.clone(),
        tree: prepared.tree.clone(),
        payload,
        events: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    conf.api = format!("http://{}", listener.local_addr()?);
    conf.authority = conf.api.clone();
    let service = app(f.clone());
    let server = tokio::spawn(async move { axum::serve(listener, service).await });
    let http = github::client()?;
    deliver(&http, &conf, &run, prepared).await?;
    let head = git::git(
        &upstream.path().join("repo.git"),
        &["rev-parse", "refs/heads/task/fixture"],
        None,
    )
    .await?;
    assert_eq!(std::str::from_utf8(&head)?.trim(), sha);
    let retained = PublicationRun {
        state: "uncertain".into(),
        commit_sha: sha,
        tree_sha: f.tree.clone(),
        ..run
    };
    recover(&http, &conf, &retained).await?;
    server.abort();
    assert_eq!(
        f.recorded(),
        [
            "sign",
            "tree",
            "commit",
            "verification",
            "author",
            "retain",
            "permit",
            "lookup",
            "input",
            "draft request",
            "uncertain",
            "lookup",
            "draft"
        ]
    );
    Ok(())
}
