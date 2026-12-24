//! Isolate the workflows grant from all other publishers and from repository code.
use super::{FrozenSource, Github, TreeDepth, Value, Zeroizing, json, parse_repository};
use crate::builder_signing::{PATH, RELEASE_COMMIT, REPOSITORY, REPOSITORY_ID};
use ayni_orchestrator_events::runtime_preparation::ADMITTED_AYNI_VERSION;

fn writable(permissions: &Value) -> bool {
    ["contents", "pull_requests", "workflows"]
        .into_iter()
        .all(|p| permissions[p] == "write")
}

fn release_matches(tag: &str, reference: &Value, release: &Value) -> bool {
    reference["ref"] == format!("refs/tags/{tag}")
        && reference["object"]["type"] == "commit"
        && reference["object"]["sha"] == RELEASE_COMMIT
        && release["tag_name"] == tag
        && release["draft"] == false
        && release["prerelease"] == false
}

fn create_only(source: &FrozenSource) -> bool {
    !source.entries.contains_key(PATH)
        && [".github", ".github/workflows"].iter().all(|path| {
            source
                .entries
                .get(*path)
                .is_some_and(|entry| entry.kind == "tree" && entry.mode == "040000")
        })
}

impl Github {
    pub(in crate::workflow) async fn builder_author(
        &self,
        installation: u64,
    ) -> Result<(String, u64, bool), &'static str> {
        let (login, id, permissions) = self.draft_author(installation, REPOSITORY_ID).await?;
        Ok((login, id, writable(&permissions)))
    }

    pub(in crate::workflow) async fn builder_token(
        &self,
        installation: u64,
        login: &str,
        id: u64,
    ) -> Result<Zeroizing<String>, &'static str> {
        let (actual, user, allowed) = self.builder_author(installation).await?;
        if !allowed || actual != login || user != id {
            return Err("github_access_denied");
        }
        self.mint(
            installation,
            Some(REPOSITORY_ID),
            json!({
                "metadata":"read", "contents":"write", "pull_requests":"write", "workflows":"write"
            }),
        )
        .await
        .map(Zeroizing::new)
    }

    pub(in crate::workflow) async fn builder_source(
        &self,
        installation: u64,
        preview: bool,
    ) -> Result<FrozenSource, &'static str> {
        let reader = self.reader(installation, REPOSITORY_ID).await?;
        let root = format!("/repositories/{REPOSITORY_ID}");
        let metadata = parse_repository(&reader.get(&root).await?)?;
        if metadata.provider_repository_id != REPOSITORY_ID
            || metadata.full_name != REPOSITORY
            || metadata.private
            || metadata.default_branch != "main"
        {
            return Err("github_access_denied");
        }
        let tag = format!("ayni-v{ADMITTED_AYNI_VERSION}");
        let reference = reader.get(&format!("{root}/git/ref/tags/{tag}")).await?;
        let release = reader.get(&format!("{root}/releases/tags/{tag}")).await?;
        if !release_matches(&tag, &reference, &release)
            || (preview && reader.default_commit("main").await?.1 != RELEASE_COMMIT)
        {
            return Err("github_source_changed");
        }
        let source = reader
            .frozen_source(RELEASE_COMMIT, TreeDepth::Recursive)
            .await?;
        if !create_only(&source) {
            return Err("github_source_changed");
        }
        Ok(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::repositories::github::parse_tree;

    #[test]
    fn release_must_be_public_stable_and_point_at_the_reviewed_commit() {
        let tag = "ayni-v0.18.0";
        let mut reference = json!({"ref":format!("refs/tags/{tag}"),"object":{"type":"commit","sha":RELEASE_COMMIT}});
        let release = json!({"tag_name":tag,"draft":false,"prerelease":false});
        assert!(release_matches(tag, &reference, &release));
        for key in ["draft", "prerelease"] {
            let mut other = release.clone();
            other[key] = json!(true);
            assert!(!release_matches(tag, &reference, &other));
        }
        reference["object"]["sha"] = json!("0".repeat(40));
        assert!(!release_matches(tag, &reference, &release));
    }

    #[test]
    fn workflow_grant_requires_all_three_permissions() {
        let permissions = json!({"contents":"write","pull_requests":"write","workflows":"write"});
        assert!(writable(&permissions));
        for key in ["contents", "pull_requests", "workflows"] {
            let mut other = permissions.clone();
            other[key] = json!("read");
            assert!(!writable(&other));
        }
    }

    #[test]
    fn workflow_must_be_new_and_have_regular_parent_trees() -> Result<(), &'static str> {
        let entry = |path| json!({"path":path,"mode":"040000","type":"tree","sha":RELEASE_COMMIT});
        let tree = json!({"sha":"root","truncated":false,"tree":[entry(".github"),entry(".github/workflows")]});
        let mut source = FrozenSource {
            repo: REPOSITORY_ID,
            token: Zeroizing::new(String::new()),
            tree_sha: "root".into(),
            entries: parse_tree(&tree, "root")?,
        };
        assert!(create_only(&source));
        let mut existing = tree;
        existing["tree"]
            .as_array_mut()
            .ok_or("missing entries")?
            .push(entry(PATH));
        source.entries = parse_tree(&existing, "root")?;
        assert!(!create_only(&source));
        source.entries.remove(PATH);
        source
            .entries
            .get_mut(".github")
            .ok_or("missing tree")?
            .mode = "120000".into();
        assert!(!create_only(&source));
        Ok(())
    }
    #[tokio::test]
    async fn only_the_pinned_repository_and_confirmed_bot_can_receive_workflow_access()
    -> Result<(), Box<dyn std::error::Error>> {
        use axum::{
            Json, Router,
            extract::{Path, State},
            http::StatusCode,
            routing::{get, post},
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let app=Router::new()
            .route("/app/installations/{id}",get(|Path(id):Path<u64>| async move {
                let grant=if id==1 { "write" } else {"read"};
                Json(json!({"id":id,"app_id":9,"app_slug":"example","suspended_at":null,
                    "permissions":{"contents":"write","pull_requests":"write","workflows":grant}}))
            }))
            .route("/users/{login}",get(|Path(login):Path<String>| async move {
                Json(json!({"login":login,"id":27,"type":"Bot"}))
            }))
            .route("/app/installations/{id}/access_tokens",post(
                |State(calls):State<Arc<AtomicUsize>>,Json(body):Json<Value>|async move {
                    assert_eq!(body["repository_ids"],json!([REPOSITORY_ID]));
                    let perms=&body["permissions"];
                    if perms!=&json!({"metadata":"read"}) {
                        calls.fetch_add(1,Ordering::Relaxed);
                        assert_eq!(*perms,json!({"metadata":"read","contents":"write","pull_requests":"write","workflows":"write"}));
                    }
                    (StatusCode::CREATED,Json(json!({"token":"fixture","permissions":perms,"repositories":[{"id":REPOSITORY_ID}]})))
                })).with_state(Arc::clone(&calls));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let github = Github {
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(2))
                .build()?,
            origin: format!("http://{}", listener.local_addr()?),
            jwt: "fixture".into(),
            app_id: 9,
        };
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let name = "example[bot]";
        assert!(github.builder_author(1).await?.2);
        assert!(github.builder_token(1, name, 28).await.is_err());
        assert!(github.builder_token(1, "someone[bot]", 27).await.is_err());
        assert!(github.builder_token(2, name, 27).await.is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        github.builder_token(1, name, 27).await?;
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        server.abort();
        Ok(())
    }
}
