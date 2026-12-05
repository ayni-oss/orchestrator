use super::{Client, Pod, Result, Secret, Supervisor, TaskRun};
use kube::{Api, api::PostParams};
use serde_json::json;

pub(super) async fn ensure(
    s: &Supervisor,
    client: Client,
    run: &TaskRun,
    pod: &Pod,
    name: &str,
) -> Result {
    let api: Api<Secret> = Api::namespaced(client, &s.namespace);
    let secret_name = format!("{name}-pull");
    let uid = pod.metadata.uid.as_deref().ok_or("missing task Pod UID")?;
    if let Some(existing) = api.get_opt(&secret_name).await? {
        if existing.immutable != Some(true)
            || existing.type_.as_deref() != Some("kubernetes.io/dockerconfigjson")
            || !existing
                .metadata
                .owner_references
                .as_ref()
                .is_some_and(|r| {
                    r.iter()
                        .any(|o| o.kind == "Pod" && o.name == name && o.uid == uid)
                })
        {
            return Err("task image access ownership mismatch".into());
        }
        return Ok(());
    }
    let mut response = s
        .http
        .post(format!(
            "{}/v1/task-supervisor/{}/{}/pull-config",
            s.url, run.command.attempt_id, run.generation
        ))
        .bearer_auth(&s.token)
        .header("x-task-pod-uid", uid)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 16384 {
            return Err("invalid task pull configuration".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let config = String::from_utf8(bytes)?;
    let secret = serde_json::from_value(
        json!({"apiVersion":"v1","kind":"Secret","metadata":{"name":secret_name,"ownerReferences":[{"apiVersion":"v1","kind":"Pod","name":name,"uid":uid,"controller":true}]},"immutable":true,"type":"kubernetes.io/dockerconfigjson","stringData":{".dockerconfigjson":config}}),
    )?;
    api.create(&PostParams::default(), &secret).await?;
    Ok(())
}
