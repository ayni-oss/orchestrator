use super::{Cli, Error, Result, attempt, v1};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{sleep, timeout};
use v1::RunStageState as Stage;

struct Observation {
    view: Value,
    active: bool,
    cursor: String,
}

pub(super) async fn observe(c: &mut Cli) -> Result<Value> {
    if c.state.workspace.is_empty() || c.state.project.is_empty() {
        return Err(Error::usage("Select a workspace and project first."));
    }
    let watching = c.args.cmd == "watch";
    if c.state.conversation.is_empty() || c.args.flag("page-token") {
        if watching {
            return Err(Error::usage(
                "Choose a conversation to watch. Use status to list plans.",
            ));
        }
        let page = c
            .workflow()
            .get_project_execution_snapshot(v1::GetProjectExecutionSnapshotRequest {
                workspace_id: c.state.workspace.clone(),
                project_id: c.state.project.clone(),
                page_token: c.args.get("page-token").unwrap_or_default().into(),
                limit: 8,
            })
            .await?
            .into_inner();
        return Ok(serde_json::to_value(page)?);
    }
    if !watching {
        let prior = super::super::State::load(&c.path)?;
        let observation = snapshot(c).await?;
        if !c.args.flag("attempt")
            && (prior.cursor != observation.cursor || prior.attempt != c.state.attempt)
        {
            c.state.cursor.clone_from(&observation.cursor);
            c.save()?;
        }
        return Ok(observation.view);
    }
    let seconds = c.args.number("timeout", 1800)?;
    if !(1..=86_400).contains(&seconds) {
        return Err(Error::usage(
            "--timeout must be between 1 and 86400 seconds",
        ));
    }
    timeout(Duration::from_secs(u64::from(seconds)), watch(c))
        .await
        .map_err(|_| {
            Error::blocked("Watch timed out. Use status or watch again. No work was cancelled.")
        })?
}

async fn watch(c: &mut Cli) -> Result<Value> {
    let previous_session = super::super::State::load(&c.path)?;
    let mut saved = previous_session.attempt;
    let mut previous = Value::Null;
    loop {
        let current = snapshot(c).await?;
        // Persist a newly selected repair once. Cursor-only refreshes must not
        // race another terminal's cancellation or overwrite a pending write.
        if !c.state.attempt.is_empty() && c.state.attempt != saved {
            c.state.cursor.clone_from(&current.cursor);
            c.save()?;
            saved.clone_from(&c.state.attempt);
        }
        if !current.active {
            return Ok(current.view);
        }
        if current.view != previous {
            c.emit(&current.view)?;
            previous = current.view;
        }
        // A watch frame only prompts a new read. Even without updates, refresh
        // periodically to observe transitions that did not advance the cursor.
        if current.cursor.is_empty() {
            sleep(Duration::from_secs(2)).await;
        } else if let Ok(result) = timeout(Duration::from_secs(5), wake(c, current.cursor)).await {
            match result {
                Ok(()) => (),
                Err(status)
                    if matches!(
                        status.code(),
                        tonic::Code::OutOfRange
                            | tonic::Code::Unavailable
                            | tonic::Code::FailedPrecondition
                    ) =>
                {
                    sleep(Duration::from_secs(1)).await;
                }
                Err(status) => return Err(status.into()),
            }
        }
    }
}

async fn wake(c: &Cli, cursor: String) -> std::result::Result<(), tonic::Status> {
    use v1::watch_conversation_response::Frame;
    let mut stream = c
        .workflow()
        .watch_conversation(v1::WatchConversationRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
            after_cursor: Some(cursor),
        })
        .await?
        .into_inner();
    while let Some(frame) = stream.message().await? {
        if !matches!(frame.frame, Some(Frame::Heartbeat(_))) {
            return Ok(());
        }
    }
    Err(tonic::Status::unavailable("Conversation watch closed"))
}

async fn snapshot(c: &mut Cli) -> Result<Observation> {
    // Status can inspect a historical attempt. Watch follows the task to
    // its current attempt, including a repair admitted during cleanup.
    if c.args.cmd != "watch" && c.args.flag("attempt") {
        let mut run = attempt(c).await?;
        let active = matches!(
            run.state.as_str(),
            "queued" | "claimed" | "reporting" | "cancelling"
        ) || run.publication.as_ref().is_some_and(|p| {
            matches!(
                p.state.as_str(),
                "queued" | "claimed" | "prepared" | "creating"
            )
        });
        run.patch.clear();
        run.saved_input_patch.clear();
        if let Some(q) = &mut run.quality {
            q.artifact.clear();
        }
        if let Some(timing) = &mut run.timing {
            timing.observed_at = None;
        }
        return Ok(Observation {
            view: json!({"attempt":run,"publicationReceipt":super::signing::receipt(&run)?}),
            active,
            cursor: String::new(),
        });
    }
    if c.state.plan.is_empty() && !c.state.task.is_empty() {
        let task = c
            .workflow()
            .get_task(v1::GetTaskRequest {
                workspace_id: c.state.workspace.clone(),
                project_id: c.state.project.clone(),
                conversation_id: c.state.conversation.clone(),
                task_id: c.state.task.clone(),
            })
            .await?
            .into_inner()
            .task
            .ok_or_else(|| Error::invalid("Missing admitted task."))?;
        c.state.plan = task.plan_id;
    }
    if c.state.plan.is_empty() {
        conversation(c).await
    } else {
        plan(c).await
    }
}

async fn conversation(c: &Cli) -> Result<Observation> {
    let snapshot = c
        .workflow()
        .get_conversation_snapshot(v1::GetConversationSnapshotRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
        })
        .await?
        .into_inner()
        .snapshot
        .ok_or_else(|| Error::invalid("Missing conversation snapshot."))?;
    Ok(Observation {
        view: json!({"conversation":snapshot}),
        active: !snapshot.nonterminal_turns.is_empty(),
        cursor: snapshot.resume_cursor,
    })
}

async fn plan(c: &mut Cli) -> Result<Observation> {
    let run = c
        .workflow()
        .get_plan_run(v1::GetPlanRunRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
            plan_id: c.state.plan.clone(),
        })
        .await?
        .into_inner()
        .run
        .ok_or_else(|| Error::invalid("Missing plan run."))?;
    if run.workspace_id != c.state.workspace
        || run.project_id != c.state.project
        || run.conversation_id != c.state.conversation
        || run.plan_id != c.state.plan
    {
        return Err(Error::conflict("Server returned a different plan."));
    }
    let selected = if c.state.task.is_empty() {
        if let [only] = run.tasks.as_slice() {
            Some(only)
        } else {
            None
        }
    } else {
        Some(
            run.tasks
                .iter()
                .find(|t| t.task_id == c.state.task)
                .ok_or_else(|| Error::conflict("This task is not part of the selected plan."))?,
        )
    };
    if let Some(task) = selected {
        if c.args.cmd == "watch"
            && !c.state.attempt.is_empty()
            && c.state.attempt != task.attempt_id
        {
            require_link(c, task).await?;
        }
        c.state.select_task(task.task_id.clone());
        c.state.attempt.clone_from(&task.attempt_id);
    }
    let receipt = if let Some(t) = selected.filter(|t| !t.publication_id.is_empty()) {
        let detail = attempt(c).await?;
        if detail
            .publication
            .as_ref()
            .is_none_or(|p| p.publication_id != t.publication_id)
        {
            return Err(Error::conflict(
                "Publication changed during lookup. Refresh status.",
            ));
        }
        super::signing::receipt(&detail)?
    } else {
        Value::Null
    };
    Ok(Observation {
        view: json!({"run":run,"publicationReceipt":receipt}),
        active: selected.map_or_else(|| run.tasks.iter().any(in_progress), in_progress),
        cursor: run.resume_cursor,
    })
}

async fn require_link(c: &Cli, task: &v1::TaskRunSnapshot) -> Result<()> {
    // A slow observer may have missed several automatic repairs.
    let mut id = task.parent_attempt_id.clone();
    let mut seen = std::collections::BTreeSet::new();
    while !id.is_empty() && seen.insert(id.clone()) {
        if id == c.state.attempt {
            return Ok(());
        }
        let parent = c
            .workflow()
            .get_task_attempt(v1::GetTaskAttemptRequest {
                workspace_id: c.state.workspace.clone(),
                project_id: c.state.project.clone(),
                conversation_id: c.state.conversation.clone(),
                task_id: task.task_id.clone(),
                attempt_id: id.clone(),
            })
            .await?
            .into_inner()
            .attempt
            .ok_or_else(|| Error::conflict("A linked attempt is unavailable."))?;
        if parent.task_id != task.task_id || parent.attempt_id != id {
            return Err(Error::conflict(
                "The repair chain does not match the selected task.",
            ));
        }
        id = parent.parent_attempt_id;
    }
    Err(Error::conflict(
        "The current attempt does not descend from the selected attempt. Use status to inspect the task.",
    ))
}

fn in_progress(task: &v1::TaskRunSnapshot) -> bool {
    [
        task.execution(),
        task.quality(),
        task.acceptance(),
        task.cleanup(),
        task.publication(),
    ]
    .iter()
    .any(|stage| matches!(stage, Stage::Queued | Stage::Running | Stage::Cancelling))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn watch_stays_on_the_selected_repair_chain() -> Result<()> {
        let mut c = Cli {
            args: super::super::super::Args::default(),
            state: super::super::super::State::default(),
            path: std::path::PathBuf::new(),
            channel: tonic::transport::Endpoint::from_static("http://127.0.0.1:1").connect_lazy(),
        };
        c.state.attempt = "first".into();
        let mut task = v1::TaskRunSnapshot {
            attempt_id: "repair".into(),
            parent_attempt_id: "first".into(),
            ..Default::default()
        };
        require_link(&c, &task).await?;
        task.parent_attempt_id.clear();
        assert!(require_link(&c, &task).await.is_err());
        Ok(())
    }
    #[test]
    fn watch_waits_for_quality_cleanup_and_publication_but_stops_for_decisions() {
        let mut task = v1::TaskRunSnapshot {
            execution: Stage::Succeeded.into(),
            quality: Stage::Running.into(),
            ..Default::default()
        };
        assert!(in_progress(&task));
        task.quality = Stage::Succeeded.into();
        task.cleanup = Stage::Running.into();
        assert!(in_progress(&task));
        task.cleanup = Stage::Succeeded.into();
        task.publication = Stage::Waiting.into();
        assert!(!in_progress(&task));
        task.publication = Stage::Queued.into();
        assert!(in_progress(&task));
        task.publication = Stage::Uncertain.into();
        assert!(!in_progress(&task));
    }
}
