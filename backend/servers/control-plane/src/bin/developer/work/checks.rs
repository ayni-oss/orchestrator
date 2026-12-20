//! Amend a single-task draft. Edited evidence never silently replaces a newer version.
use super::{Cli, Error, Result, Value, json, v1};
use serde::{Deserialize, Serialize};
use std::io::Write as _;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checks {
    plan_id: String,
    version_id: String,
    task_key: String,
    criteria: Vec<String>,
    engineering: v1::EngineeringGrant,
    judgment_ids: Vec<String>,
    allowance: v1::TaskExecutionAllowance,
}

pub(super) async fn citations(c: &Cli, turn: &str) -> Result<Value> {
    let calls = c
        .workflow()
        .list_provider_calls(v1::ListProviderCallsRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
        })
        .await?
        .into_inner()
        .calls;
    Ok(serde_json::to_value(
        calls
            .into_iter()
            .filter(|call| call.turn_id == turn)
            .flat_map(|call| call.repository_citations)
            .collect::<Vec<_>>(),
    )?)
}

fn export(c: &Cli, template: &Checks) -> Result<Value> {
    if let Some(path) = c.args.get("output") {
        let path = std::path::Path::new(path);
        let parent = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let mut f = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut f, template)?;
        f.write_all(b"\n")?;
        f.as_file().sync_all()?;
        f.persist_noclobber(path).map_err(|e| e.error)?;
        return Ok(
            json!({"path":path,"next":"Edit the checks and permissions, then use plan checks --grant PATH."}),
        );
    }
    Ok(serde_json::to_value(template)?)
}

pub(super) async fn edit(c: &mut Cli, mut version: v1::PlanVersion) -> Result<Value> {
    let content = version
        .content
        .as_mut()
        .ok_or_else(|| Error::invalid("Missing plan."))?;
    let [spec] = content.tasks.as_mut_slice() else {
        return Err(Error::blocked("Choose a single-task plan to edit checks."));
    };
    let Some(path) = c.args.get("grant") else {
        return export(
            c,
            &Checks {
                plan_id: version.plan_id,
                version_id: version.id,
                task_key: spec.key.clone(),
                criteria: spec.acceptance_criteria.clone(),
                judgment_ids: spec.judgment_ids.clone(),
                engineering: spec
                    .engineering
                    .clone()
                    .unwrap_or_else(|| v1::EngineeringGrant {
                        read: spec.source_paths.clone(),
                        edit: spec.source_paths.clone(),
                        max_rounds: 2,
                        ..Default::default()
                    }),
                allowance: spec.allowance.unwrap_or(v1::TaskExecutionAllowance {
                    max_seconds: 1200,
                    max_tokens: 10240,
                }),
            },
        );
    };
    if c.args.flag("output") {
        return Err(Error::usage("Use one of --grant and --output."));
    }
    let raw = std::fs::read(path)?;
    if raw.len() > 256 * 1024 {
        return Err(Error::usage("Edited checks exceed 256 KiB."));
    }
    let edited: Checks = serde_json::from_slice(&raw)?;
    let expected = (&version.plan_id, &version.id, &spec.key);
    if (&edited.plan_id, &edited.version_id, &edited.task_key) != expected {
        return Err(Error::conflict(
            "Review the current plan version and export its checks again.",
        ));
    }
    spec.source_paths.clone_from(&edited.engineering.read);
    spec.engineering = Some(edited.engineering);
    spec.judgment_ids = edited.judgment_ids;
    spec.acceptance_criteria = edited.criteria;
    spec.allowance = Some(edited.allowance);
    spec.scope = "Read and change files only as enumerated by the reviewed permissions.".into();
    spec.execution_limits="All attempts share one time and token allowance. Publication requires independent acceptance and separate approval.".into();
    let req = v1::RevisePlanRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        plan_id: version.plan_id,
        expected_version_id: version.id,
        content: version.content,
        idempotency_key: Cli::key(),
    };
    revise(c, req).await
}

pub(super) async fn revise(c: &mut Cli, req: v1::RevisePlanRequest) -> Result<Value> {
    c.begin("RevisePlan", &req)?;
    let revised = c.workflow().revise_plan(req).await?.into_inner();
    let version = revised
        .version
        .as_ref()
        .ok_or_else(|| Error::invalid("No revised version returned."))?;
    c.state.select_plan(version.plan_id.clone());
    c.finish("RevisePlan")?;
    Ok(json!({"draft":revised,"next":"Review the revised plan. No execution was authorized."}))
}
