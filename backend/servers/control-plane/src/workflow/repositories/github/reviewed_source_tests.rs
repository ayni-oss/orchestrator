use super::{Client, Duration, Github, Value, json};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    routing::{get, post},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const COMMIT: &str = "1111111111111111111111111111111111111111";
const TREE: &str = "2222222222222222222222222222222222222222";
const BLOB: &str = "ce013625030ba8dba906f756967f9e9ca394464a";

async fn mint(
    State(mints): State<Arc<AtomicUsize>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let permissions = json!({"contents": "read", "metadata": "read"});
    assert_eq!(
        body,
        json!({"permissions": permissions, "repository_ids": [42]})
    );
    mints.fetch_add(1, Ordering::Relaxed);
    (
        StatusCode::CREATED,
        Json(
            json!({"token":"read-fixture", "permissions":permissions, "repositories":[{"id":42}]}),
        ),
    )
}

async fn objects(headers: HeaderMap, uri: Uri) -> (StatusCode, Json<Value>) {
    assert_eq!(headers["authorization"], "Bearer read-fixture");
    let path = uri.path();
    let value = match path {
        "/repositories/42" => {
            json!({"id":42, "full_name":"owner/repo", "private":true, "default_branch":"main"})
        }
        "/repositories/42/git/ref/heads/release/work" => {
            json!({"ref":"refs/heads/release/work", "object":{"type":"commit", "sha":COMMIT}})
        }
        path if path == format!("/repositories/42/git/commits/{COMMIT}") => {
            json!({"sha":COMMIT, "tree":{"sha":TREE}})
        }
        path if path == format!("/repositories/42/git/trees/{TREE}") && uri.query().is_none() => {
            json!({"sha":TREE, "truncated":false, "tree":[
                {"path":".ayni.lock", "sha":BLOB, "mode":"100644", "type":"blob", "size":6}
            ]})
        }
        path if path == format!("/repositories/42/git/blobs/{BLOB}") => {
            json!({"sha":BLOB, "size":6, "encoding":"base64", "content":"aGVsbG8K"})
        }
        _ => return (StatusCode::NOT_FOUND, Json(Value::Null)),
    };
    (StatusCode::OK, Json(value))
}

#[tokio::test]
#[ignore = "requires loopback networking; run cargo xtask test loopback"]
async fn reviewed_lock_reuses_the_scoped_token_requires_loopback()
-> Result<(), Box<dyn std::error::Error>> {
    let mints = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route(
            "/app/installations/21",
            get(|| async { Json(json!({"id":21, "app_id":9})) }),
        )
        .route("/app/installations/21/access_tokens", post(mint))
        .route("/repositories/{*path}", get(objects))
        .with_state(Arc::clone(&mints));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let github = Github {
        client: Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()?,
        origin: format!("http://{}", listener.local_addr()?),
        jwt: "app-fixture".into(),
        app_id: 9,
    };
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let (commit, source) = github.reviewed_source(21, 42, "release/work").await?;
    assert_eq!(commit, COMMIT);
    assert_eq!(source.tree_sha, TREE);
    assert_eq!(
        github.frozen_blob(&source, ".ayni.lock").await?.as_deref(),
        Some(b"hello\n".as_slice())
    );
    assert_eq!(source.into_read_token().as_str(), "read-fixture");
    assert_eq!(mints.load(Ordering::Relaxed), 1);
    server.abort();
    Ok(())
}
