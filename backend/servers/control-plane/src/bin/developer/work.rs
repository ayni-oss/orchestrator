//! Plan admission and execution are distinct decisions. A retry sends exactly
//! the retained command, even when a plan, branch or runtime has since changed.
use super::{Cli, Error, Result, v1};
use serde_json::{Value, json};

#[path = "work/checks.rs"]
mod checks;
#[path = "work/request.rs"]
mod request;
#[cfg(test)]
#[path = "work/tests.rs"]
mod tests;

pub(super) async fn execute(c: &mut Cli) -> Result<Value> {
    if c.state.workspace.is_empty() || c.state.project.is_empty() {
        return Err(Error::usage("Select a workspace and project first."));
    }
    if matches!(c.args.cmd.as_str(), "request" | "continue") {
        return request::submit(c).await;
    }
    if c.state.conversation.is_empty() {
        return Err(Error::usage("Select a conversation with --conversation."));
    }
    if !c.args.pos.is_empty() {
        return Err(Error::usage("Use --plan or --task to select work."));
    }
    match c.args.cmd.as_str() {
        "plan review" | "plan approve" | "plan checks" => plan(c).await,
        "run" => run(c).await,
        _ => Err(Error::usage("Unknown work command.")),
    }
}

async fn plan(c: &mut Cli) -> Result<Value> {
    if c.args.cmd == "plan checks"
        && let Some(req) = c.pending("RevisePlan")?
    {
        return checks::revise(c, req).await;
    }
    if c.args.cmd == "plan approve"
        && let Some(req) = c.pending("ApprovePlan")?
    {
        return admit(c, req).await;
    }
    if c.state.plan.is_empty() {
        let plans = c
            .workflow()
            .list_plans(v1::ListPlansRequest {
                workspace_id: c.state.workspace.clone(),
                project_id: c.state.project.clone(),
                conversation_id: c.state.conversation.clone(),
            })
            .await?
            .into_inner()
            .plans;
        let [head] = plans.as_slice() else {
            return Err(Error::usage(if plans.is_empty() {
                "No plan yet. Check the conversation status."
            } else {
                "This conversation has multiple plans. Select one with --plan."
            }));
        };
        c.state.select_plan(head.id.clone());
        c.save()?;
    }
    let version = c
        .workflow()
        .get_plan_version(v1::GetPlanVersionRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
            plan_id: c.state.plan.clone(),
            version_id: String::new(),
        })
        .await?
        .into_inner()
        .version
        .ok_or_else(|| Error::invalid("Missing plan version."))?;
    if c.args.cmd == "plan checks" {
        return checks::edit(c, version).await;
    }
    let checked = c
        .workflow()
        .validate_plan_version(v1::ValidatePlanVersionRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            conversation_id: c.state.conversation.clone(),
            plan_id: c.state.plan.clone(),
            expected_version_id: version.id.clone(),
            content_digest: version.content_digest.clone(),
        })
        .await?
        .into_inner();
    let mut preview = plan_preview(&version, &checked)?;
    if let Some(origin) = &version.provenance {
        preview["citations"] = checks::citations(c, &origin.source_turn_id).await?;
    }
    if c.args.cmd == "plan review" {
        return c.preview("plan approve", &preview);
    }
    if !checked.approval_blockers.is_empty() {
        return Err(Error::blocked(format!(
            "Plan approval blocked. Review the plan again. {}",
            preview["validation"]["approvalBlockers"]
        )));
    }
    if !c.approve("plan approve", &preview)? {
        return c.preview("plan approve", &preview);
    }
    let req = v1::ApprovePlanRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        idempotency_key: Cli::key(),
        plan_id: c.state.plan.clone(),
        expected_version_id: version.id,
        content_digest: version.content_digest,
    };
    admit(c, req).await
}

fn plan_preview(
    version: &v1::PlanVersion,
    checked: &v1::ValidatePlanVersionResponse,
) -> Result<Value> {
    let retained = (&version.plan_id, &version.id, &version.content_digest);
    if version.content.is_none()
        || retained
            != (
                &checked.plan_id,
                &checked.version_id,
                &checked.content_digest,
            )
    {
        return Err(Error::conflict("Plan changed during review. Review again."));
    }
    Ok(json!({
        "version": version,
        "validation": checked,
        "effect": "Approve this exact plan and admit its tasks. Execution requires separate review."
    }))
}

async fn admit(c: &mut Cli, req: v1::ApprovePlanRequest) -> Result<Value> {
    c.begin("ApprovePlan", &req)?;
    let admitted = c.workflow().approve_plan(req).await?.into_inner();
    let receipt = admitted
        .approval
        .ok_or_else(|| Error::invalid("Missing plan approval."))?;
    let task = match receipt.task_ids.as_slice() {
        [one] => one.clone(),
        _ => String::new(),
    };
    c.state.select_task(task);
    c.finish("ApprovePlan")?;
    Ok(
        json!({"approval": receipt, "tasks": admitted.tasks, "next": if c.state.task.is_empty() {
            "Select a task with run --task ID."
        } else {
            "Use run to review the exact execution inputs."
        }}),
    )
}

fn task_request(c: &Cli) -> Result<v1::GetTaskRequest> {
    if c.state.task.is_empty() || c.state.conversation.is_empty() {
        return Err(Error::usage(
            "Select an approved task with --conversation and --task.",
        ));
    }
    Ok(v1::GetTaskRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        task_id: c.state.task.clone(),
    })
}

async fn task(c: &Cli, req: v1::GetTaskRequest) -> Result<v1::AdmittedTask> {
    let task = c
        .workflow()
        .get_task(req)
        .await?
        .into_inner()
        .task
        .ok_or_else(|| Error::invalid("Missing admitted task."))?;
    if task.id != c.state.task
        || task.conversation_id != c.state.conversation
        || task.workspace_id != c.state.workspace
        || task.project_id != c.state.project
        || (!c.state.plan.is_empty() && c.state.plan != task.plan_id)
    {
        return Err(Error::conflict(
            "Task does not match the selected scope and plan.",
        ));
    }
    Ok(task)
}

async fn configuration(c: &Cli) -> Result<v1::AgentConfiguration> {
    v1::project_service_client::ProjectServiceClient::new(c.channel.clone())
        .get_agent_configuration(v1::GetAgentConfigurationRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            revision_id: String::new(),
        })
        .await?
        .into_inner()
        .configuration
        .ok_or_else(|| Error::invalid("Missing project configuration."))
}

async fn run(c: &mut Cli) -> Result<Value> {
    if let Some(req) = c.pending("StartReviewedTask")? {
        return start(c, req).await;
    }
    let selected = task_request(c)?;
    let admitted = task(c, selected.clone()).await?;
    let review = c
        .workflow()
        .review_task_run(v1::ReviewTaskRunRequest {
            workspace_id: selected.workspace_id.clone(),
            project_id: selected.project_id.clone(),
            conversation_id: selected.conversation_id.clone(),
            task_id: selected.task_id.clone(),
        })
        .await?
        .into_inner();
    let preview = run_preview(&admitted, &review, &configuration(c).await?)?;
    if let Some(p) = &review.preflight
        && !p.blockers.is_empty()
    {
        return Err(Error::blocked(p.blockers.join(" ")));
    }
    if !c.approve("run", &preview)? {
        return c.preview("run", &preview);
    }
    let req = v1::StartReviewedTaskRequest {
        task: Some(selected),
        review: Some(review),
        idempotency_key: Cli::key(),
    };
    start(c, req).await
}

fn run_preview(
    task: &v1::AdmittedTask,
    review: &v1::ReviewTaskRunResponse,
    config: &v1::AgentConfiguration,
) -> Result<Value> {
    let inputs = review
        .inputs
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing reviewed inputs."))?;
    let spec = task
        .specification
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing reviewed task specification."))?;
    if review.preflight.as_ref().is_some_and(|p| {
        p.plan_content_digest != task.content_digest
            || p.configuration_revision_id != config.revision_id
    }) || spec.repository != inputs.repository
        || spec.source_ref != inputs.source_ref
        || spec.allowance.is_some_and(|limits| {
            limits.max_tokens != inputs.max_tokens || limits.max_seconds != inputs.max_seconds
        })
    {
        return Err(Error::conflict("Run inputs differ from the approved task."));
    }
    if spec.engineering.is_some() && review.preflight.is_none() {
        return Err(Error::blocked(
            "The server did not include a budget review for this engineering task.",
        ));
    }
    let warning = if u64::from(inputs.max_tokens)
        < config
            .max_input_tokens
            .saturating_add(config.max_output_tokens)
    {
        "The approved task total is smaller than the combined model limits. Input reservations reduce the available output. Review --tokens on a new plan if needed."
    } else {
        "Project input and output limits still apply. The model receives whole files and must return the full contents of each changed file."
    };
    Ok(json!({
        "task": task, "review": review,
        "project_model": {
            "provider": config.provider, "model": config.model,
            "configuration_revision_id": config.revision_id,
            "max_input_tokens": config.max_input_tokens, "max_output_tokens": config.max_output_tokens,
            "warning": warning
        },
        "file_access": if spec.engineering.is_some(){
            "The engineering grant lists separate read, edit, create and delete permissions. Review all four lists."
        }else if spec.source_paths.is_empty() {
            "No file selection. The worker uses the whole repository within its context bounds."
        } else {
            "Only the listed files are available for model input and changes."
        },
        "effect": if spec.engineering.is_some(){
            "Authorize coding, the listed commands, managed and independent checks, and automatic repairs within the shared allowance. Model calls may incur charges. Publication requires a separate review."
        }else{
            "Start coding and managed checks with the reviewed limits. Model usage may incur charges. Independent acceptance and publication are unavailable without a reviewed grant."
        }
    }))
}

async fn start(c: &mut Cli, req: v1::StartReviewedTaskRequest) -> Result<Value> {
    c.begin("StartReviewedTask", &req)?;
    let prepared = c
        .workflow()
        .start_reviewed_task(req)
        .await?
        .into_inner()
        .preparation
        .ok_or_else(|| Error::invalid("Missing run preparation."))?;
    c.state.attempt.clone_from(&prepared.attempt_id);
    c.finish("StartReviewedTask")?;
    if prepared.attempt_id.is_empty() {
        return Err(Error::blocked(format!(
            "Run blocked. {}",
            prepared.blockers.join(", ")
        )));
    }
    Ok(json!({"preparation": prepared, "next": "Use watch to follow the run."}))
}
