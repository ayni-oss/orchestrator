//! Request an exact depth-one snapshot using stateless Git upload-pack. No checkout or hooks.
use ayni_orchestrator_events::task_publication::{github_repository, oid};
use tonic::Status;
const LIMIT: usize = 8 * 1024 * 1024;
pub(super) async fn snapshot(
    repository: &str,
    commit: &str,
    token: &str,
) -> Result<Vec<u8>, Status> {
    if github_repository(repository).as_deref() != Some(repository) || !oid(commit) {
        return Err(Status::invalid_argument("Invalid snapshot identity."));
    }
    let want = format!("want {commit} shallow no-progress ofs-delta\n");
    let body = format!("{:04x}{want}000ddeepen 1\n00000009done\n", want.len() + 4);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|_| Status::internal("Git transport unavailable."))?;
    let mut response = client
        .post(format!("{repository}/git-upload-pack"))
        .basic_auth("x-access-token", Some(token))
        .header("User-Agent", "ayni-orchestrator")
        .header("Content-Type", "application/x-git-upload-pack-request")
        .header("Accept", "application/x-git-upload-pack-result")
        .body(body)
        .send()
        .await
        .map_err(|_| Status::unavailable("Repository snapshot unavailable."))?;
    if !response.status().is_success() {
        return Err(Status::failed_precondition(
            "GitHub rejected the repository snapshot request.",
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| Status::unavailable("Repository snapshot interrupted."))?
    {
        if bytes.len() + chunk.len() > LIMIT + 256 {
            return Err(Status::resource_exhausted("Task source exceeds 8 MiB."));
        }
        bytes.extend_from_slice(&chunk);
    }
    let framed = format!("0034shallow {commit}00000008NAK\n");
    let framed_lf = format!("0035shallow {commit}\n00000008NAK\n");
    let pack = [
        framed.as_bytes(),
        framed_lf.as_bytes(),
        b"00000008NAK\n",
        b"0008NAK\n",
    ]
    .into_iter()
    .find_map(|prefix| bytes.strip_prefix(prefix))
    .filter(|pack| pack.starts_with(b"PACK") && pack.len() <= LIMIT)
    .ok_or_else(|| Status::failed_precondition("Repository returned an invalid Git snapshot."))?;
    Ok(pack.to_vec())
}
