//! Configure an existing validated connection without handling provider credentials.
use super::super::Args;
use super::{Cli, Error, ProjectServiceClient, Result, Value, json, v1};
use v1::connection_service_client::ConnectionServiceClient;
use v1::{AgentConfiguration, Connection, UpdateAgentConfigurationRequest as Update};

#[cfg(test)]
#[path = "project_model_tests.rs"]
mod tests;

const METHOD: &str = "UpdateAgentConfiguration";
const ACTION: &str = "project model";

fn eligible(conn: &Connection) -> bool {
    conn.provider == "openai"
        && conn.capability == "llm"
        && conn.enabled
        && conn.status == "ready"
        && !conn.active_credential_revision.is_empty()
        && !conn.id.is_empty()
        && conn.revision > 0
}

async fn connections(c: &Cli) -> Result<Vec<Connection>> {
    let mut client = ConnectionServiceClient::new(c.channel.clone());
    let mut ready = Vec::new();
    let mut after_id = String::new();
    loop {
        let page = client
            .list_connections(v1::ListConnectionsRequest {
                after_id: after_id.clone(),
                limit: 100,
            })
            .await?
            .into_inner();
        ready.extend(page.connections.into_iter().filter(|conn| {
            eligible(conn) && c.args.get("connection").is_none_or(|id| id == conn.id)
        }));
        if page.next_after_id.is_empty() {
            return Ok(ready);
        }
        if after_id == page.next_after_id {
            return Err(Error::invalid("Connection cursor did not advance."));
        }
        after_id = page.next_after_id;
    }
}

fn choose<'a>(ready: &'a [Connection], model: &str) -> Result<&'a Connection> {
    if model.len() > 128 || ayni_orchestrator_api::validation::display_name(model, "model").is_err()
    {
        return Err(Error::usage(
            "Choose a discovered model name up to 128 bytes.",
        ));
    }
    let mut matching = ready
        .iter()
        .filter(|conn| conn.models.iter().any(|name| name == model));
    let selected = matching.next().ok_or_else(|| Error::blocked(
        "No ready OpenAI connection offers that model. Run project model to check the available names and IDs."
    ))?;
    if matching.next().is_some() {
        return Err(Error::usage(
            "Multiple connections offer this model. Choose --connection ID.",
        ));
    }
    Ok(selected)
}

fn proposed(
    args: &Args,
    current: &AgentConfiguration,
    model: &str,
    conn: &Connection,
) -> Result<AgentConfiguration> {
    let limit = |key: &str, fallback: u64| -> Result<u64> {
        args.get(key).map_or(Ok(fallback), |s| {
            s.parse()
                .map_err(|_| Error::usage(format!("Invalid --{key}. Use a positive integer.")))
        })
    };
    let input = limit("input-tokens", current.max_input_tokens)?;
    let output = limit("output-tokens", current.max_output_tokens)?;
    if !(1..=1_000_000).contains(&input) || !(16..=100_000).contains(&output) {
        return Err(Error::usage(
            "Choose 1 to 1000000 input tokens and 16 to 100000 output tokens.",
        ));
    }
    let total = limit("total-tokens", current.max_total_tokens.max(input + output))?;
    if !(input + output..=1_100_000).contains(&total) {
        return Err(Error::usage(
            "Total tokens must cover input plus output and stay within 1100000.",
        ));
    }
    Ok(AgentConfiguration {
        provider: "openai".into(),
        model: model.into(),
        connection_id: conn.id.clone(),
        revision_id: String::new(),
        max_input_tokens: input,
        max_output_tokens: output,
        max_total_tokens: total,
        ..current.clone()
    })
}

fn summary(config: &AgentConfiguration) -> Value {
    json!({
        "provider": config.provider, "model": config.model, "connectionId": config.connection_id,
        "maxInputTokens": config.max_input_tokens, "maxOutputTokens": config.max_output_tokens,
        "maxTotalTokens": config.max_total_tokens, "idleTimeoutSeconds": config.idle_timeout_seconds
    })
}

fn review(
    project: &str,
    current: &AgentConfiguration,
    proposed: &AgentConfiguration,
    conn: &Connection,
) -> Value {
    json!({
        "workspaceId": current.workspace_id, "projectId": project,
        "expectedRevisionId": current.revision_id, "connectionRevision": conn.revision,
        "current": summary(current), "proposed": summary(proposed),
        "effect": "Save settings for future work in this project. Instructions and idle timeout stay unchanged. No model request is sent. Future model calls may incur charges."
    })
}

pub(super) async fn execute(c: &mut Cli) -> Result<Value> {
    if let Some(req) = c.pending(METHOD)? {
        return save(c, req).await;
    }
    let project = &c.state.project;
    let workspace = &c.state.workspace;
    if workspace.is_empty() || project.is_empty() {
        return Err(Error::usage(
            "Select a project with project use or project create first.",
        ));
    }
    let current = ProjectServiceClient::new(c.channel.clone())
        .get_agent_configuration(v1::GetAgentConfigurationRequest {
            project_id: project.clone(),
            workspace_id: workspace.clone(),
            revision_id: String::new(),
        })
        .await?
        .into_inner()
        .configuration
        .filter(|v| !v.revision_id.is_empty() && v.workspace_id == *workspace)
        .ok_or_else(|| Error::invalid("Missing configuration for this project."))?;
    let ready = connections(c).await?;
    let Some(model) = c.args.pos.first() else {
        return Ok(json!({
            "projectId": project, "workspaceId": workspace,
            "revisionId": current.revision_id, "current": summary(&current),
            "connections": ready.iter().map(|conn| json!({
                "connectionId":conn.id, "displayName":conn.display_name,
                "revision": conn.revision, "models":conn.models
            })).collect::<Vec<_>>(),
            "next": if ready.is_empty() {
                "Check the connection ID or import and validate an enabled OpenAI connection."
            } else {
                "Use project model MODEL --connection ID to review settings."
            }
        }));
    };
    let conn = choose(&ready, model)?;
    let next = proposed(&c.args, &current, model, conn)?;
    let preview = review(project, &current, &next, conn);
    if !c.approve(ACTION, &preview)? {
        return c.preview(ACTION, &preview);
    }
    let req = Update {
        project_id: project.clone(),
        expected_revision_id: current.revision_id,
        idempotency_key: Cli::key(),
        configuration: Some(next),
    };
    save(c, req).await
}

async fn save(c: &mut Cli, req: Update) -> Result<Value> {
    let proposed = req
        .configuration
        .as_ref()
        .filter(|config| {
            config.workspace_id == c.state.workspace && req.project_id == c.state.project
        })
        .ok_or_else(|| Error::conflict("Pending configuration belongs to a different project."))?;
    c.begin(METHOD, &req)?;
    let mut saved = ProjectServiceClient::new(c.channel.clone())
        .update_agent_configuration(req.clone())
        .await?
        .into_inner()
        .configuration
        .ok_or_else(|| Error::invalid("Missing configuration receipt."))?;
    let revision = std::mem::take(&mut saved.revision_id);
    if revision.is_empty() || revision == req.expected_revision_id || &saved != proposed {
        return Err(Error::invalid(
            "Saved configuration differs from the reviewed project settings.",
        ));
    }
    c.state
        .receipts
        .insert("configuration".into(), revision.clone());
    c.finish(METHOD)?;
    Ok(json!({
        "workspaceId": saved.workspace_id, "projectId":req.project_id,
        "savedRevisionId": revision, "configuration": summary(&saved)
    }))
}
