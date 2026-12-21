use super::*;
use axum::{
    Json, Router,
    extract::{Query, Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::Mutex;

mod workflows;

const REPO: &str = "fixture/runtime";
const BASE: &str = "1111111111111111111111111111111111111111";
const TREE: &str = "2222222222222222222222222222222222222222";
const NEW_TREE: &str = "3333333333333333333333333333333333333333";
const HEAD: &str = "4444444444444444444444444444444444444444";
const BRANCH: &str = "chore/upgrade-abc";
const TITLE: &str = "chore(ayni): upgrade to 0.18.0";
const BOT: &str = "fixture[bot]";
const EMAIL: &str = "17+fixture[bot]@users.noreply.github.com";
const LOCK: &str = "replacement\n";
const BLOB: &str = "4804f74bd089c942c2bb4eeb116c16cc3398bf0a";

fn review() -> RepositoryUpgrade {
    RepositoryUpgrade {
        source: Some(v1::ReviewRepositoryUpgradeRequest {
            expected_commit_sha: BASE.into(),
            base_branch: "alpha".into(),
            ..Default::default()
        }),
        repository: REPO.into(),
        provider_repository_id: 42,
        branch: BRANCH.into(),
        title: TITLE.into(),
        proposed_lock_digest: sha256_fingerprint(LOCK),
        bot_login: BOT.into(),
        bot_user_id: 17,
        ..Default::default()
    }
}

fn message(title: &str) -> String {
    format!("{title}\n\nSigned-off-by: {BOT} <{EMAIL}>\nai-generated: true\n")
}

fn tree(sha: &str, lock: &str) -> Value {
    json!({"sha":sha, "truncated": false, "tree":[
        {"path":".ayni.lock","mode":"100644","type":"blob","sha":lock},
        {"path":"src","mode":"040000","type":"tree","sha":BASE}
    ]})
}

struct Target {
    repository: &'static str,
    repository_id: u64,
    base: &'static str,
    commit: &'static str,
    title: &'static str,
    path: &'static str,
    contents: &'static str,
}

struct Fixture {
    target: Target,
    subtrees: BTreeMap<&'static str, Value>,
    repository_id: u64,
    base: &'static str,
    branch: Option<&'static str>,
    signed: Value,
    author: Value,
    tree: Value,
    pull: Option<Value>,
    writes: Vec<String>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new(Target {
            repository: REPO,
            repository_id: 42,
            base: "alpha",
            commit: BASE,
            title: TITLE,
            path: ".ayni.lock",
            contents: LOCK,
        })
    }
}

impl Fixture {
    fn new(target: Target) -> Self {
        let parent = target.commit;
        let message = message(target.title);
        let payload = format!(
            "tree {NEW_TREE}\nparent {parent}\nauthor {BOT} <{EMAIL}> 100 +0000\ncommitter GitHub <noreply@github.com> 100 +0000\n\n{message}"
        );
        Self {
            repository_id: target.repository_id,
            target,
            subtrees: BTreeMap::new(),
            base: parent,
            branch: None,
            signed: json!({"sha":HEAD,"tree":{"sha":NEW_TREE},"parents":[{"sha":parent}],
                "message":message, "author":{"name":BOT,"email":EMAIL},
                "verification":{"verified":true,"reason":"valid","signature":"fixture","payload":payload}
            }),
            author: json!({"type":"Bot","id":17,"login":BOT}),
            tree: tree(NEW_TREE, BLOB),
            pull: None,
            writes: vec![],
        }
    }

    fn get(&self, path: &str, query: &BTreeMap<String, String>) -> Response {
        if let Some(tree) = path
            .strip_prefix("/git/trees/")
            .and_then(|id| self.subtrees.get(id))
        {
            return Json(tree).into_response();
        }
        let target = &self.target;
        let value = match path {
            "" => json!({"id":self.repository_id, "full_name":target.repository}),
            s if s == format!("/git/ref/heads/{}", target.base) => {
                json!({"ref":format!("refs/heads/{}", target.base),"object":{"type":"commit","sha":self.base}})
            }
            "/git/ref/heads/chore/upgrade-abc" if self.branch.is_some() => json!({
                "ref":format!("refs/heads/{BRANCH}"),"object":{"type":"commit","sha":self.branch}
            }),
            "/pulls" => {
                assert_eq!(query["state"], "all");
                let owner = target.repository.split('/').next().unwrap_or_default();
                assert_eq!(query["head"], format!("{owner}:{BRANCH}"));
                json!(self.pull.iter().collect::<Vec<_>>())
            }
            s if s == format!("/git/commits/{}", target.commit) => {
                json!({"sha":target.commit,"tree":{"sha":TREE}})
            }
            s if s == format!("/git/trees/{TREE}") => tree(TREE, BASE),
            s if s == format!("/git/trees/{NEW_TREE}") => self.tree.clone(),
            s if s == format!("/git/commits/{HEAD}") => self.signed.clone(),
            s if s == format!("/commits/{HEAD}") => json!({"sha":HEAD,"author":self.author}),
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        Json(value).into_response()
    }

    fn post(&mut self, path: &str, body: &Value) -> Response {
        self.writes.push(path.into());
        let target = &self.target;
        let result = match path {
            "/git/trees" => {
                assert_eq!(
                    *body,
                    json!({"base_tree":TREE, "tree":[
                        {"path":target.path,"mode":"100644","type":"blob","content":target.contents}
                    ]})
                );
                json!({"sha": NEW_TREE})
            }
            "/git/commits" => {
                assert_eq!(
                    *body,
                    json!({"tree":NEW_TREE,"parents":[target.commit],"message":message(target.title)})
                );
                json!({"sha":HEAD})
            }
            "/git/refs" => {
                assert_eq!(
                    *body,
                    json!({"ref":format!("refs/heads/{BRANCH}"),"sha":HEAD})
                );
                self.branch = Some(HEAD);
                // Simulate an interrupted response after GitHub has written the ref.
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            "/pulls" => {
                assert_eq!(body["draft"], true);
                assert_eq!(body["maintainer_can_modify"], false);
                assert_eq!(body["base"], target.base);
                assert_eq!(body["head"], BRANCH);
                assert_eq!(body["title"], target.title);
                if target.path == builder::PATH {
                    let text = body["body"].as_str().unwrap_or_default();
                    assert!(text.contains("Cosign") && text.contains(builder::PATH));
                    assert!(!text.to_lowercase().contains("orchestrator"));
                }
                self.pull = Some(json!({
                    "number":7,"state":"open","draft":true,"user":self.author,"title":target.title,
                    "head":{"repo":{"id":self.repository_id},"ref":BRANCH,"sha":HEAD},
                    "base":{"repo":{"id":self.repository_id},"ref":target.base,"sha":target.commit}
                }));
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        (StatusCode::CREATED, Json(result)).into_response()
    }
}

async fn github(
    State(state): State<Arc<Mutex<Fixture>>>,
    Query(query): Query<BTreeMap<String, String>>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, 32768).await.unwrap_or_default();
    let mut fixture = state.lock().await;
    let prefix = format!("/repos/{}", fixture.target.repository);
    let Some(path) = parts.uri.path().strip_prefix(&prefix) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if parts.method == Method::GET {
        return fixture.get(path, &query);
    }
    assert_eq!(parts.method, Method::POST);
    let body = serde_json::from_slice(&bytes).unwrap_or_default();
    fixture.post(path, &body)
}

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn fixture() -> TestResult<(Publisher, Arc<Mutex<Fixture>>)> {
    serve(Fixture::default()).await
}

async fn serve(initial: Fixture) -> TestResult<(Publisher, Arc<Mutex<Fixture>>)> {
    let repository = initial.target.repository.into();
    let state = Arc::new(Mutex::new(initial));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = reqwest::Url::parse(&format!("http://{}", listener.local_addr()?))?;
    let router = Router::new()
        .fallback(github)
        .with_state(Arc::clone(&state));
    tokio::spawn(async move { axum::serve(listener, router).await });
    Ok((
        Publisher {
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()?,
            origin,
            repository,
            token: Zeroizing::new("fixture-token".into()),
        },
        state,
    ))
}

#[tokio::test]
async fn confirms_interrupted_ref_and_draft_without_duplicate_writes() -> TestResult {
    let (publisher, state) = fixture().await?;
    let review = review();
    let upgrade = Draft::lock(&publisher, &review, TREE, LOCK)?;
    let result = upgrade.publish().await?;
    assert_eq!(result.url, "https://github.com/fixture/runtime/pull/7");
    assert_eq!(result.head_sha, HEAD);
    assert_eq!(result.state, "draft");
    assert_eq!(upgrade.publish().await?, result);
    {
        let mut f = state.lock().await;
        f.branch = None;
        f.pull.as_mut().ok_or("missing pull")?["state"] = json!("closed");
    }
    assert_eq!(upgrade.publish().await?.state, "closed");
    {
        let mut f = state.lock().await;
        f.base = HEAD;
        let pull = f.pull.as_mut().ok_or("missing pull")?;
        pull["base"]["sha"] = json!(HEAD);
        pull["merged_at"] = json!("2026-01-01T00:00:00Z");
        drop(f);
    }
    assert_eq!(upgrade.publish().await?.state, "merged");
    assert_eq!(
        state.lock().await.writes,
        ["/git/trees", "/git/commits", "/git/refs", "/pulls"]
    );
    Ok(())
}

#[tokio::test]
async fn rejects_changed_source_and_unverified_objects_before_ref_creation() -> TestResult {
    let (publisher, state) = fixture().await?;
    let review = review();
    assert!(Draft::lock(&publisher, &review, TREE, "different").is_err());
    let upgrade = Draft::lock(&publisher, &review, TREE, LOCK)?;
    state.lock().await.repository_id = 43;
    assert!(upgrade.publish().await.is_err());
    {
        let mut f = state.lock().await;
        f.repository_id = 42;
        f.base = HEAD;
    }
    assert!(upgrade.publish().await.is_err());
    assert!(state.lock().await.writes.is_empty());
    {
        let mut f = state.lock().await;
        f.base = BASE;
        f.tree["tree"][1]["sha"] = json!(HEAD);
    }
    assert!(upgrade.publish().await.is_err());
    assert_eq!(state.lock().await.writes, ["/git/trees"]);
    {
        let mut f = state.lock().await;
        f.tree = tree(NEW_TREE, BLOB);
        f.signed["verification"]["verified"] = json!(false);
    }
    assert!(upgrade.publish().await.is_err());
    assert_eq!(
        state.lock().await.writes,
        ["/git/trees", "/git/trees", "/git/commits"]
    );
    Ok(())
}

#[tokio::test]
async fn only_an_exact_signed_branch_can_resume_publication() -> TestResult {
    let (publisher, state) = fixture().await?;
    let review = review();
    let upgrade = Draft::lock(&publisher, &review, TREE, LOCK)?;
    for (field, invalid) in [
        ("/verification/payload", json!("other")),
        ("/parents/0/sha", json!(HEAD)),
        ("/message", json!(TITLE)),
        ("/author/email", json!("other")),
    ] {
        let mut f = Fixture {
            branch: Some(HEAD),
            ..Default::default()
        };
        *f.signed.pointer_mut(field).ok_or("missing field")? = invalid;
        *state.lock().await = f;
        assert!(upgrade.publish().await.is_err());
        assert!(state.lock().await.writes.is_empty());
    }
    {
        let mut f = state.lock().await;
        f.signed = Fixture::default().signed;
        f.author["id"] = json!(19);
    }
    assert!(upgrade.publish().await.is_err());
    state.lock().await.author["id"] = json!(17);
    assert_eq!(upgrade.publish().await?.head_sha, HEAD);
    state.lock().await.pull.as_mut().ok_or("missing pull")?["base"]["ref"] = json!("main");
    assert!(upgrade.publish().await.is_err());
    assert_eq!(state.lock().await.writes, ["/pulls"]);
    Ok(())
}
