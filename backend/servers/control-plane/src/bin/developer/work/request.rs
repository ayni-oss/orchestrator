//! Scoped requests produce operator-authored drafts. A free-form request
//! starts a separately approved turn scoped to a frozen source snapshot.
use super::super::{observe, repo};
use super::{Cli, Error, Result, Value, configuration, json, task, task_request, v1};
use ayni_orchestrator_events::{
    plan_proposals::TaskExecutionAllowance,
    task_execution::valid_source_paths,
    task_publication::{base_branch, github_repository},
};

pub(super) async fn submit(c: &mut Cli) -> Result<Value> {
    if let Some(req) = c.pending("CreatePlan")? {
        return create(c, req).await;
    }
    if matches!(c.args.cmd.as_str(), "request" | "continue")
        && let Some(req) = c.pending("SendMessage")?
    {
        return send(c, req).await;
    }
    let text = c.args.pos.join(" ");
    let objective = text.trim();
    if objective.is_empty() {
        return Err(Error::usage(
            "Provide the objective as a positional argument.",
        ));
    }
    let files = c.args.all("file");
    if c.args.flag("approve") && !files.is_empty() {
        return Err(Error::usage(
            "Scoped requests only create drafts. Review with plan review, then use plan approve.",
        ));
    }
    let target = if files.is_empty() {
        return discuss(c, objective).await;
    } else if c.args.cmd == "continue" {
        follow_up(c).await?
    } else {
        resolve(c).await?
    };
    let allowance = TaskExecutionAllowance {
        max_seconds: c.args.number("seconds", 1200)?,
        max_tokens: c.args.number("tokens", 10_240)?,
    };
    let (content, follows_plan_id) =
        draft(objective, target, files, c.args.all("criterion"), allowance)?;
    conversation(c, &content.title).await?;
    let req = v1::CreatePlanRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        idempotency_key: Cli::key(),
        follows_plan_id,
        content: Some(content),
    };
    create(c, req).await
}

async fn conversation(c: &mut Cli, title: &str) -> Result<()> {
    if !c.state.conversation.is_empty() {
        return Ok(());
    }
    let req = c
        .pending("CreateConversation")?
        .unwrap_or_else(|| v1::CreateConversationRequest {
            workspace_id: c.state.workspace.clone(),
            project_id: c.state.project.clone(),
            idempotency_key: Cli::key(),
            title: title.into(),
        });
    c.begin("CreateConversation", &req)?;
    let created = c
        .workflow()
        .create_conversation(req)
        .await?
        .into_inner()
        .conversation
        .ok_or_else(|| Error::invalid("Missing created conversation."))?;
    c.state.select_conversation(created.id);
    c.finish("CreateConversation")
}

async fn create(c: &mut Cli, req: v1::CreatePlanRequest) -> Result<Value> {
    c.begin("CreatePlan", &req)?;
    let response = c.workflow().create_plan(req).await?.into_inner();
    let version = response
        .version
        .ok_or_else(|| Error::invalid("Missing created plan."))?;
    c.state.select_plan(version.plan_id.clone());
    c.finish("CreatePlan")?;
    Ok(
        json!({"version": version, "receipt": response.receipt, "next": "Use plan review before approval."}),
    )
}

async fn discuss(c: &mut Cli, objective: &str) -> Result<Value> {
    if ["criterion", "tokens", "seconds"]
        .iter()
        .any(|key| c.args.get(key).is_some())
    {
        return Err(Error::usage(
            "Task criteria and limits require at least one --file.",
        ));
    }
    let (repository_id, branch, publication_id) = planning_scope(c).await?;
    let content = objective.to_owned();
    if content.len() > 16_384
        || content
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        return Err(Error::usage(
            "Planning messages must fit in 16384 bytes without control characters.",
        ));
    }
    let configuration = configuration(c).await?;
    let preview = json!({
        "workspace_id": c.state.workspace,
        "project_id": c.state.project,
        "conversation_id": c.state.conversation,
        "message": content,
        "repository_id":repository_id,"branch":branch,"publication_id":publication_id,
        "provider": configuration.provider,
        "model": configuration.model,
        "configuration_revision_id": configuration.revision_id,
        "max_total_tokens": configuration.max_total_tokens,
        "effect": "Authorize planning and bounded repository reads. Selected source may be sent to the configured model and incur charges. This does not start execution."
    });
    if !c.approve(&c.args.cmd, &preview)? {
        return c.preview(&c.args.cmd, &preview);
    }
    conversation(c, title(objective)).await?;
    let req = v1::SendMessageRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        idempotency_key: Cli::key(),
        repository_id,
        branch,
        publication_id,
        content,
    };
    send(c, req).await
}

async fn planning_scope(c: &mut Cli) -> Result<(String, String, String)> {
    if c.args.cmd == "continue" {
        let target = follow_up(c).await?;
        let publication = target
            .source_ref
            .strip_prefix("refs/heads/task/")
            .ok_or_else(|| Error::invalid("Expected the retained task branch."))?;
        return Ok((String::new(), String::new(), publication.into()));
    }
    if c.args.flag("repo") || c.args.flag("base") || !c.state.repository.is_empty() {
        let target = resolve(c).await?;
        let branch = target
            .source_ref
            .trim_start_matches("refs/heads/")
            .to_owned();
        return Ok((c.state.repository.clone(), branch, String::new()));
    }
    Ok(Default::default())
}

async fn send(c: &mut Cli, req: v1::SendMessageRequest) -> Result<Value> {
    c.begin("SendMessage", &req)?;
    let receipt = c
        .workflow()
        .send_message(req)
        .await?
        .into_inner()
        .receipt
        .ok_or_else(|| Error::invalid("Missing planning receipt."))?;
    c.state.select_plan(String::new());
    c.state
        .receipts
        .insert("planningTurn".into(), receipt.turn_id.clone());
    c.finish("SendMessage")?;
    Ok(json!({"receipt": receipt, "next": "Use watch to follow the planning turn."}))
}

pub(super) struct Target {
    pub(super) repository: String,
    pub(super) source_ref: String,
    pub(super) follows: String,
    pub(super) files: Vec<String>,
}

async fn resolve(c: &mut Cli) -> Result<Target> {
    let repo = repo::resolve(c, c.args.get("repo").unwrap_or_default()).await?;
    if !repo::readiness(c, &repo.id).await?.workspace_available {
        return Err(Error::blocked(
            "The repository is outside this workspace. Review repo allow first.",
        ));
    }
    let source_ref = source_ref(c.args.get("base").unwrap_or(&repo.default_branch))?;
    c.state.repository = repo.id;
    Ok(Target {
        repository: format!("https://github.com/{}.git", repo.full_name),
        source_ref,
        files: Vec::new(),
        follows: String::new(),
    })
}

pub(super) fn source_ref(base: &str) -> Result<String> {
    let branch = base.strip_prefix("refs/heads/").unwrap_or(base);
    let reference = format!("refs/heads/{branch}");
    if base_branch(&reference).is_none()
        || branch.starts_with("task/")
        || branch.starts_with("refs/")
    {
        return Err(Error::usage(
            "Use a branch name for --base. Use continue for a published task branch.",
        ));
    }
    Ok(reference)
}

async fn follow_up(c: &Cli) -> Result<Target> {
    if c.args.get("repo").is_some() || c.args.get("base").is_some() {
        return Err(Error::usage(
            "A continuation inherits the repository and branch from the published attempt.",
        ));
    }
    let admitted = task(c, task_request(c)?).await?;
    let attempt = observe::attempt(c).await?;
    revision(&admitted, &attempt)
}

pub(super) fn revision(task: &v1::AdmittedTask, attempt: &v1::TaskAttempt) -> Result<Target> {
    let published = attempt
        .publication
        .as_ref()
        .ok_or_else(|| Error::blocked("Select an attempt with a published PR."))?;
    let spec = task
        .specification
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing prior task specification."))?;
    if published.state != "draft"
        || published.pr_number == 0
        || !matches!(published.pr_state.as_str(), "draft" | "open")
    {
        return Err(Error::blocked(
            "The retained publication must identify an open pull request.",
        ));
    }
    let original = attempt.revision_target.as_ref().map_or_else(
        || published.publication_id.as_str(),
        |prior| prior.publication_id.as_str(),
    );
    if (&task.id, &published.attempt_id) != (&attempt.task_id, &attempt.attempt_id)
        || published.repository != spec.repository
        || original.is_empty()
        || published.branch != format!("task/{original}")
        || attempt
            .revision_target
            .as_ref()
            .is_some_and(|prior| prior.pr_number != published.pr_number)
    {
        return Err(Error::conflict(
            "Publication does not match the selected task and PR.",
        ));
    }
    Ok(Target {
        repository: published.repository.clone(),
        source_ref: format!("refs/heads/{}", published.branch),
        follows: task.plan_id.clone(),
        files: spec.source_paths.clone(),
    })
}

fn title(objective: &str) -> &str {
    let line = objective
        .split(char::is_control)
        .next()
        .unwrap_or_default()
        .trim();
    line[..line.floor_char_boundary(256)].trim_end()
}

pub(super) fn draft(
    objective: &str,
    target: Target,
    files: Vec<String>,
    mut criteria: Vec<String>,
    allowance: TaskExecutionAllowance,
) -> Result<(v1::PlanContent, String)> {
    let files = if files.is_empty() {
        target.files
    } else {
        files
    };
    if files.is_empty() || !valid_source_paths(&files) {
        return Err(Error::usage(
            "Choose 1–64 unique, relative --file paths. Ayni policy, lock and internal paths are protected.",
        ));
    }
    if !allowance.is_valid() {
        return Err(Error::usage("Use --seconds 1–3600 and --tokens 1–200000."));
    }
    if github_repository(&target.repository).as_deref() != Some(target.repository.as_str())
        || base_branch(&target.source_ref).is_none()
    {
        return Err(Error::invalid(
            "Expected a catalog GitHub repository and branch.",
        ));
    }
    if objective.len() > 4096 || title(objective).is_empty() {
        return Err(Error::usage(
            "Use an objective of 1–4096 bytes with a title on the first line.",
        ));
    }
    if criteria.is_empty() {
        criteria.push(objective.to_owned());
    }
    if criteria.len() > 16
        || criteria
            .iter()
            .any(|value| value.trim().is_empty() || value.len() > 2048)
    {
        return Err(Error::usage(
            "Supply up to 16 nonempty --criterion values, each at most 2048 bytes.",
        ));
    }
    let task = v1::PlanTaskSpecification {
        key: "change".into(),
        objective: objective.into(),
        scope: "Read and change only the listed files.".into(),
        out_of_scope: "All other files.".into(),
        acceptance_criteria: criteria,
        repository: target.repository,
        source_ref: target.source_ref,
        source_paths: files,
        execution_limits: "One reviewed coding run with separate publication approval.".into(),
        allowance: Some(v1::TaskExecutionAllowance {
            max_seconds: allowance.max_seconds,
            max_tokens: allowance.max_tokens,
        }),
        ..Default::default()
    };
    Ok((
        v1::PlanContent {
            title: title(objective).into(),
            objective: objective.into(),
            scope: task.scope.clone(),
            out_of_scope: task.out_of_scope.clone(),
            tasks: vec![task],
            ..Default::default()
        },
        target.follows,
    ))
}
