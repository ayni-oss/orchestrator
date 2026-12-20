//! Price the exact bounded first request using the worker's encoder. No provider dispatch.
use super::{
    PlanScope, PlanTaskSpecification, RequestContext, Status, WorkflowStore, precondition,
    provider,
    repositories::github::{FrozenSource, Github},
    v1,
};
use ayni_orchestrator_events::task_execution::{TaskCommand, TaskFile, digest};
use ayni_orchestrator_providers::coding;

pub(super) async fn inspect(
    store: &WorkflowStore,
    scope: PlanScope<'_>,
    source: (&Github, &FrozenSource),
    spec: &PlanTaskSpecification,
    identity: (&str, &str),
    c: &RequestContext,
) -> Result<v1::TaskPreflight, Status> {
    let (github, tree) = source;
    let (commit, plan) = identity;
    let config = store
        .get_scoped_agent_configuration(scope.workspace, scope.project, "")
        .await
        .map_err(|e| c.store(&e))?;
    let goal = store.task_goal(scope).await.map_err(|e| c.store(&e))?;
    let mut files = Vec::new();
    let mut size = 0;
    for path in &spec.source_paths {
        let bytes = github
            .frozen_blob(tree, path)
            .await
            .map_err(|e| provider(c, e))?
            .ok_or_else(|| precondition(c, "An approved file is missing at this commit."))?;
        size += bytes.len();
        if size > 128 * 1024 || bytes.contains(&0) {
            return Err(precondition(
                c,
                "Choose a smaller UTF-8 source selection under 128 KiB.",
            ));
        }
        files.push(TaskFile {
            path: path.clone(),
            content: String::from_utf8(bytes)
                .map_err(|_| precondition(c, "Choose UTF-8 source files."))?,
        });
    }
    if let Some(grant) = &spec.engineering {
        for path in &grant.create {
            if github
                .frozen_blob(tree, path)
                .await
                .map_err(|e| provider(c, e))?
                .is_some()
            {
                return Err(precondition(c, "A proposed new file already exists."));
            }
        }
    }
    let task = TaskCommand {
        attempt_id: uuid::Uuid::nil().to_string(),
        source_commit: commit.into(),
        instructions: config.instructions,
        model: config.model,
        provider: config.provider,
        configuration_revision_id: config.revision_id,
        project_goal: goal,
        objective: spec.objective.clone(),
        scope: spec.scope.clone(),
        out_of_scope: spec.out_of_scope.clone(),
        acceptance_criteria: spec.acceptance_criteria.clone(),
        execution_limits: spec.execution_limits.clone(),
        engineering: spec.engineering.clone(),
        source_paths: spec.source_paths.clone(),
        max_input_tokens: config.max_input_tokens,
        max_output_tokens: config.max_output_tokens,
        max_tokens: spec.reviewed_allowance().max_tokens,
        content_digest: plan.into(),
        ..Default::default()
    };
    price(&task, &files, config.max_total_tokens).map_err(|_| {
        precondition(
            c,
            "Cannot prepare this model request. Check the project model.",
        )
    })
}

fn price(
    task: &TaskCommand,
    files: &[TaskFile],
    per_call: u64,
) -> Result<v1::TaskPreflight, ayni_orchestrator_providers::responses::ResponseError> {
    let ceiling = u64::from(task.max_tokens);
    let mut preview = v1::TaskPreflight {
        configuration_revision_id: task.configuration_revision_id.clone(),
        model: task.model.clone(),
        source_bytes: files.iter().map(|f| f.content.len() as u64).sum(),
        max_input_tokens: task.max_input_tokens,
        max_output_tokens: task.max_output_tokens,
        cumulative_tokens: ceiling,
        max_rounds: task.engineering.as_ref().map_or(1, |g| g.max_rounds),
        plan_content_digest: task.content_digest.clone(),
        goal_digest: digest(task.project_goal.as_bytes()),
        ..Default::default()
    };
    if files.is_empty() {
        preview
            .blockers
            .push("Select at least one source file for coding.".into());
    }
    if task.provider == "scripted" {
        return Ok(preview);
    }
    let prepared = coding::prepare(
        &task.model,
        &task.instructions,
        &task.coding_context(files),
        u64::MAX,
        u64::MAX,
        u64::MAX,
    )?;
    let input = prepared.reserved_input_tokens;
    preview.reserved_input_tokens = input;
    preview.reserved_output_tokens = task
        .max_output_tokens
        .min(ceiling.min(per_call).saturating_sub(input));
    if input > task.max_input_tokens {
        preview.blockers.push(format!("Source requires {input} input tokens under the conservative reservation. Increase the project input limit or reduce scope."));
    }
    if preview.reserved_output_tokens < 16 {
        preview.blockers.push(format!(
            "Reserve at least {} total tokens per call and per task, with at least 16 for output.",
            input.saturating_add(16)
        ));
    }
    Ok(preview)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preflight_counts_encoded_source_and_rejects_exhausted_allowance() {
        let mut task = TaskCommand {
            model: "test".into(),
            max_tokens: 32,
            max_input_tokens: 100,
            max_output_tokens: 2048,
            ..Default::default()
        };
        let files = vec![TaskFile {
            path: "test.rs".into(),
            content: "\\n".repeat(200),
        }];
        let first = price(&task, &files, 8192).unwrap_or_else(|_| panic!("invalid fixture"));
        assert_eq!(first.source_bytes, 400);
        assert!(first.reserved_input_tokens > 400);
        assert_eq!(first.blockers.len(), 2);
        task.max_input_tokens = first.reserved_input_tokens;
        task.max_tokens = 50_000;
        let fits = price(&task, &files, first.reserved_input_tokens + 128)
            .unwrap_or_else(|_| panic!("invalid fixture"));
        assert_eq!(fits.reserved_output_tokens, 128);
        assert!(fits.blockers.is_empty());
    }
}
