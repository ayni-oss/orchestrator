//! A plan can be reviewed and approved before its repository runtime is ready.
use super::{PlanContent, PlanTaskSpecification, TaskExecutionAllowance};
use crate::store::repositories::RepositoryReadiness;
use ayni_orchestrator_events::task_publication::{base_branch, github_repository};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanApprovalBlocker {
    UnresolvedQuestions,
    NoTasks,
    MissingAcceptanceCriteria,
    AlreadyApproved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskReviewBlocker {
    UnresolvedInputs,
    RepositoryRequired,
    BranchRequired,
    UpstreamSelectionRequired,
    WorkspaceAccessRequired,
    SourceUnavailable,
    ProjectAssociationRequired,
    VerifiedRuntimeRequired,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PlanValidation {
    pub plan_id: String,
    pub version_id: String,
    pub content_digest: String,
    pub approval_blockers: Vec<PlanApprovalBlocker>,
    pub tasks: Vec<PlanTaskValidation>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PlanTaskValidation {
    pub reviewed_task: PlanTaskSpecification,
    pub task_key: String,
    pub missing_acceptance_criteria: bool,
    pub review_blockers: Vec<TaskReviewBlocker>,
    pub allowance: TaskExecutionAllowance,
}

impl PlanContent {
    pub(crate) fn scope_blockers(&self) -> Vec<PlanApprovalBlocker> {
        let mut blockers = Vec::new();
        if !self.unresolved_questions.is_empty() {
            blockers.push(PlanApprovalBlocker::UnresolvedQuestions);
        }
        if self.tasks.is_empty() {
            blockers.push(PlanApprovalBlocker::NoTasks);
        }
        if self
            .tasks
            .iter()
            .any(|task| task.acceptance_criteria.is_empty())
        {
            blockers.push(PlanApprovalBlocker::MissingAcceptanceCriteria);
        }
        blockers
    }
}

impl PlanTaskSpecification {
    /// The initial reviewed run has numeric defaults even when the draft omitted them.
    #[must_use]
    pub fn reviewed_allowance(&self) -> TaskExecutionAllowance {
        self.allowance.unwrap_or(TaskExecutionAllowance {
            max_seconds: 1_200,
            max_tokens: 10_240,
        })
    }

    pub(crate) fn catalog_url(&self) -> Option<&str> {
        // ReviewTaskRun requires the exact catalog URL including the .git suffix.
        github_repository(&self.repository)
            .is_some_and(|url| url == self.repository)
            .then_some(self.repository.as_str())
    }

    pub(crate) fn validation(&self, readiness: Option<&RepositoryReadiness>) -> PlanTaskValidation {
        let mut blockers = Vec::new();
        if !self.unresolved_inputs.is_empty() {
            blockers.push(TaskReviewBlocker::UnresolvedInputs);
        }
        if base_branch(&self.source_ref).is_none() {
            blockers.push(TaskReviewBlocker::BranchRequired);
        }
        if !self.depends_on.is_empty() {
            blockers.push(TaskReviewBlocker::UpstreamSelectionRequired);
        }
        if self.catalog_url().is_none() {
            blockers.push(TaskReviewBlocker::RepositoryRequired);
        } else if let Some(repo) = readiness.filter(|repo| repo.workspace_available) {
            if !repo.project_associated {
                blockers.push(TaskReviewBlocker::ProjectAssociationRequired);
            }
            if !repo.source_ready {
                blockers.push(TaskReviewBlocker::SourceUnavailable);
            } else if repo.preparation_id.is_none() {
                blockers.push(TaskReviewBlocker::VerifiedRuntimeRequired);
            }
        } else {
            blockers.push(TaskReviewBlocker::WorkspaceAccessRequired);
        }
        PlanTaskValidation {
            reviewed_task: self.clone(),
            task_key: self.key.clone(),
            missing_acceptance_criteria: self.acceptance_criteria.is_empty(),
            review_blockers: blockers,
            allowance: self.reviewed_allowance(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_scope_and_unavailable_source_are_independent() {
        let mut plan = PlanContent::default();
        assert_eq!(plan.scope_blockers(), [PlanApprovalBlocker::NoTasks]);
        plan.tasks.push(PlanTaskSpecification {
            key: "change".into(),
            repository: "https://github.com/example/project.git".into(),
            source_ref: "refs/heads/main".into(),
            ..Default::default()
        });
        assert_eq!(
            plan.scope_blockers(),
            [PlanApprovalBlocker::MissingAcceptanceCriteria]
        );
        plan.tasks[0]
            .acceptance_criteria
            .push("Build succeeds".into());
        assert!(plan.scope_blockers().is_empty());
        let repository = RepositoryReadiness {
            workspace_available: true,
            project_associated: true,
            source_ready: false,
            preparation_id: None,
            repository_url: plan.tasks[0].repository.clone(),
        };
        assert_eq!(
            plan.tasks[0].validation(Some(&repository)).review_blockers,
            [TaskReviewBlocker::SourceUnavailable]
        );
    }

    #[test]
    fn invalid_source_declarations_do_not_match_catalog_or_branch() {
        let task = PlanTaskSpecification {
            repository: "https://github.com/example/project".into(),
            source_ref: "refs/heads/../other".into(),
            ..Default::default()
        };
        assert!(task.catalog_url().is_none());
        assert_eq!(
            task.validation(None).review_blockers,
            [
                TaskReviewBlocker::BranchRequired,
                TaskReviewBlocker::RepositoryRequired,
            ]
        );
    }
}
