//! Request an exact depth-one snapshot using stateless Git upload-pack. No checkout or hooks.
use super::{RequestContext, v1};
use ayni_orchestrator_events::task_execution::MAX_SOURCE_PACK;
use ayni_orchestrator_events::task_publication::{github_repository, oid};
use tonic::{Code, Status};

pub(super) enum SnapshotError {
    Identity,
    Unavailable,
    RateLimited,
    Rejected,
    TooLarge,
    InvalidPack,
}

impl SnapshotError {
    pub(super) fn status(&self, context: &RequestContext) -> Status {
        use v1::ErrorReason;
        let (code, reason, message) = match self {
            Self::Identity => (
                Code::InvalidArgument,
                ErrorReason::InvalidInput,
                "Invalid snapshot identity.",
            ),
            Self::Unavailable => (
                Code::Unavailable,
                ErrorReason::RepositorySourceUnavailable,
                "Repository snapshot unavailable.",
            ),
            Self::RateLimited => (
                Code::ResourceExhausted,
                ErrorReason::RepositorySourceUnavailable,
                "Repository snapshot request rate limited.",
            ),
            Self::Rejected => (
                Code::FailedPrecondition,
                ErrorReason::FailedPrecondition,
                "GitHub rejected the repository snapshot request.",
            ),
            Self::TooLarge => (
                Code::ResourceExhausted,
                ErrorReason::BoundExceeded,
                "Task source exceeds 8 MiB.",
            ),
            Self::InvalidPack => (
                Code::FailedPrecondition,
                ErrorReason::FailedPrecondition,
                "Repository returned an invalid Git snapshot.",
            ),
        };
        context.status(code, reason, message)
    }
}
pub(super) async fn snapshot(
    repository: &str,
    commit: &str,
    token: &str,
) -> Result<Vec<u8>, SnapshotError> {
    if github_repository(repository).as_deref() != Some(repository) || !oid(commit) {
        return Err(SnapshotError::Identity);
    }
    let want = format!("want {commit} shallow no-progress ofs-delta\n");
    let body = format!("{:04x}{want}000ddeepen 1\n00000009done\n", want.len() + 4);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| SnapshotError::Unavailable)?;
    let mut response = client
        .post(format!("{repository}/git-upload-pack"))
        .basic_auth("x-access-token", Some(token))
        .header("User-Agent", "ayni-orchestrator")
        .header("Content-Type", "application/x-git-upload-pack-request")
        .header("Accept", "application/x-git-upload-pack-result")
        .body(body)
        .send()
        .await
        .map_err(|_| SnapshotError::Unavailable)?;
    if response.status().is_server_error() {
        return Err(SnapshotError::Unavailable);
    }
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
        || (response.status() == reqwest::StatusCode::FORBIDDEN
            && (response.headers().contains_key("retry-after")
                || response
                    .headers()
                    .get("x-ratelimit-remaining")
                    .is_some_and(|v| v == "0")))
    {
        return Err(SnapshotError::RateLimited);
    }
    if !response.status().is_success() {
        return Err(SnapshotError::Rejected);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| SnapshotError::Unavailable)?
    {
        if bytes.len() + chunk.len() > MAX_SOURCE_PACK + 256 {
            return Err(SnapshotError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    let framed = format!("0034shallow {commit}00000008NAK\n");
    let framed_lf = format!("0035shallow {commit}\n00000008NAK\n");
    let prefix = [
        framed.as_bytes(),
        framed_lf.as_bytes(),
        b"00000008NAK\n",
        b"0008NAK\n",
    ]
    .into_iter()
    .find(|prefix| bytes.starts_with(prefix))
    .ok_or(SnapshotError::InvalidPack)?;
    let pack = &bytes[prefix.len()..];
    if pack.len() > MAX_SOURCE_PACK {
        return Err(SnapshotError::TooLarge);
    }
    if !pack.starts_with(b"PACK") {
        return Err(SnapshotError::InvalidPack);
    }
    bytes.drain(..prefix.len());
    Ok(bytes)
}
