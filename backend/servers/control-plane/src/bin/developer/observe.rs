//! Observe retained work without granting authority. Mutating commands persist
//! the exact request before dispatch, including recovery and publication.
use super::{Cli, Error, Result, v1};
use serde_json::Value;

#[path = "observe/candidate.rs"]
mod candidate;
#[path = "observe/evidence.rs"]
mod evidence;
#[path = "observe/publication.rs"]
mod publication;
#[path = "observe/recovery.rs"]
mod recovery;
#[path = "observe/signing.rs"]
mod signing;
#[path = "observe/status.rs"]
mod status;

pub(super) async fn execute(c: &mut Cli) -> Result<Value> {
    match c.args.cmd.as_str() {
        "status" | "watch" => status::observe(c).await,
        "diff" | "quality" | "evidence" => evidence::show(c).await,
        "steps" => candidate::steps(c).await,
        "decide" => candidate::decide(c).await,
        "publish" => publication::publish(c).await,
        "cancel" => publication::cancel(c).await,
        "recovery list" => recovery::list(c).await,
        "recovery propose" | "recovery answer" => recovery::record(c).await,
        "recovery confirm" => recovery::confirm(c).await,
        _ => Err(Error::usage("Unknown observation command")),
    }
}

fn selection(c: &Cli) -> Result<v1::GetTaskAttemptRequest> {
    let s = &c.state;
    if [
        &s.workspace,
        &s.project,
        &s.conversation,
        &s.task,
        &s.attempt,
    ]
    .iter()
    .any(|id| id.is_empty())
    {
        return Err(Error::usage(
            "Select a workspace, project, conversation, task and attempt. Use status to find their IDs.",
        ));
    }
    Ok(v1::GetTaskAttemptRequest {
        workspace_id: s.workspace.clone(),
        project_id: s.project.clone(),
        conversation_id: s.conversation.clone(),
        task_id: s.task.clone(),
        attempt_id: s.attempt.clone(),
    })
}

pub(super) async fn attempt(c: &Cli) -> Result<v1::TaskAttempt> {
    let selected = selection(c)?;
    let run = c
        .workflow()
        .get_task_attempt(selected)
        .await?
        .into_inner()
        .attempt
        .ok_or_else(|| Error::blocked("The selected attempt is unavailable"))?;
    if run.task_id != c.state.task || run.attempt_id != c.state.attempt {
        return Err(Error::conflict(
            "Server returned a different task or attempt",
        ));
    }
    Ok(run)
}
