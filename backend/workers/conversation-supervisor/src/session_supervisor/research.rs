//! Only the supervisor can contact both the session and trusted source authority.
use super::{ProviderRuntime, RuntimeResult, bounded_json};
use ayni_orchestrator_events::research::{Answer, Query, Relay};
use std::time::Duration;

async fn answer(
    client: &reqwest::Client,
    runtime: &ProviderRuntime,
    command: &[u8],
    query: &Query,
) -> RuntimeResult<Answer> {
    let mut url = reqwest::Url::parse(&runtime.authority_url)?;
    url.set_path("/v1/session-research");
    let response = client
        .post(url)
        .timeout(Duration::from_secs(24))
        .bearer_auth(runtime.authority_token.trim())
        .json(&serde_json::json!({"query":query,"command_bytes":command}))
        .send()
        .await?
        .error_for_status()?;
    bounded_json(response, 128 * 1024).await
}

pub(super) async fn forward(
    client: &reqwest::Client,
    runtime: &ProviderRuntime,
    worker_url: &str,
    token: &str,
    command: &[u8],
    id: &str,
    digest: &str,
) {
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let endpoint = format!("{worker_url}/v1/provider-research");
    let relay = |response| {
        client
            .post(&endpoint)
            .timeout(Duration::from_secs(3))
            .bearer_auth(token)
            .json(&Relay {
                command_id: id.into(),
                command_digest: digest.into(),
                response,
            })
    };
    loop {
        interval.tick().await;
        let Ok(response) = relay(None)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        else {
            continue;
        };
        let Ok(Some(query)) = bounded_json::<Option<Query>>(response, 32 * 1024).await else {
            continue;
        };
        if !query.valid() {
            continue;
        }
        let result = answer(client, runtime, command, &query)
            .await
            .unwrap_or(Answer {
                invocation_id: query.invocation_id,
                output: None,
            });
        let _ = relay(Some(result)).send().await;
    }
}
