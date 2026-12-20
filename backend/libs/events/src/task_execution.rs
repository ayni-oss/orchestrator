//! Bounded task handoff on the authenticated supervisor authority, within v1.
use hmac::{Hmac, Mac as _};
mod engineering;
mod protected;
pub use engineering::{BehaviorProbe, EngineeringGrant, ProbeResult};
pub use protected::{credential_input, protected_input};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
/// Reviewed scope shared by the publication acceptance driver and scripted worker.
pub const SCRIPTED_PUBLICATION_GRANT: &str =
    include_str!("task_execution/publication_fixture.json");
pub const MAX_SOURCE_PACK: usize = 8 * 1024 * 1024;
pub const MAX_PATCH: usize = 60 * 1024;
/// Frozen coding/recovery context, including the complete retained quality artifact.
pub const MAX_TASK_COMMAND_BYTES: usize = 2 * 1024 * 1024;
/// Reserve JSON wrapper/coding-result space beyond the two retained contexts.
pub const MAX_TASK_SUPERVISOR_RESPONSE_BYTES: usize =
    MAX_TASK_COMMAND_BYTES + crate::task_quality::MAX_QUALITY_OUTCOME_BYTES + 256 * 1024;
/// The report envelope is separate from its encoded quality outcome.
pub const MAX_TASK_WORKER_REQUEST_BYTES: usize =
    crate::task_quality::MAX_QUALITY_OUTCOME_BYTES + 64 * 1024;
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engineering: Option<EngineeringGrant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_target: Option<crate::task_publication::RevisionTarget>,
    pub attempt_id: String,
    pub task_id: String,
    pub workspace_id: String,
    pub project_id: String,
    pub conversation_id: String,
    pub plan_id: String,
    pub version_id: String,
    pub content_digest: String,
    pub approval_id: String,
    pub configuration_revision_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider_credential_revision: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime_preparation_id: String,
    pub generation: u64,
    pub repository: String,
    pub source_commit: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_paths: Vec<String>,
    pub source_pack_digest: String,
    pub lock_digest: String,
    pub runtime_image: String,
    pub max_seconds: u32,
    pub max_tokens: u32,
    pub objective: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_goal: String,
    pub scope: String,
    pub out_of_scope: String,
    pub acceptance_criteria: Vec<String>,
    pub execution_limits: String,
    pub instructions: String,
    pub provider: String,
    pub model: String,
    pub max_input_tokens: u64,
    pub max_output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<TaskRecoveryCommand>,
}
/// Bounded UTF-8 repository file supplied to the coding model.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFile {
    pub path: String,
    pub content: String,
}

impl TaskCommand {
    /// Only the trusted dispatcher can issue paid calls for reviewed engineering runs.
    #[must_use]
    pub fn provider_supported(&self) -> bool {
        self.engineering.is_none()
            || EngineeringGrant::supports_provider(
                &self.provider,
                &self.provider_credential_revision,
            )
    }

    /// Created files may enter a later repair's context after they were written.
    #[must_use]
    pub fn can_read(&self, path: &str) -> bool {
        if !readable_source_path(path) {
            return false;
        }
        let contains = |paths: &[String]| paths.iter().any(|p| p == path);
        self.engineering.as_ref().map_or_else(
            || self.source_paths.is_empty() || contains(&self.source_paths),
            |grant| contains(&grant.read) || (self.recovery.is_some() && contains(&grant.create)),
        )
    }

    /// Build the same provider input in the worker ledger and trusted dispatcher.
    #[must_use]
    pub fn coding_context(&self, files: &[TaskFile]) -> serde_json::Value {
        use serde_json::json;
        let mut task = json!({"objective":self.objective,"scope":self.scope,"out_of_scope":self.out_of_scope,"acceptance_criteria":self.acceptance_criteria,"execution_limits":self.execution_limits,"source_commit":self.source_commit,"source_paths":self.source_paths,"attempt_id":self.attempt_id,"recovery":self.recovery.as_ref().map(|r|json!({"parent_attempt_id":r.parent_attempt_id,"action":r.action,"explanation":r.explanation,"quality_reason":r.quality_reason,"quality_evidence":r.quality_artifact,"answers":r.answers})),"files":files});
        if !self.project_goal.is_empty() {
            task["project_goal"] = json!(self.project_goal);
        }
        if let Some(grant) = &self.engineering {
            // External checks and their expected results stay with the verifier.
            if self.recovery.is_some() {
                task["recovery"]["quality_evidence"] = json!("");
            }
            task["permissions"] = json!({
                "read": grant.read, "edit": grant.edit, "create": grant.create,
                "delete": grant.delete, "commands": grant.commands,
            });
        }
        task
    }
}
impl EngineeringGrant {
    /// Repairs require a retained credential revision, except for credential-free fixtures.
    #[must_use]
    pub fn supports_provider(provider: &str, credential_revision: &str) -> bool {
        match provider {
            "scripted" => credential_revision.is_empty(),
            "openai" => !credential_revision.trim().is_empty(),
            _ => false,
        }
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecoveryCommand {
    pub parent_attempt_id: String,
    pub proposal_id: String,
    pub proposal_digest: String,
    pub action: String,
    pub explanation: String,
    pub seed_patch: String,
    pub seed_patch_digest: String,
    pub quality_reason: String,
    pub quality_artifact: String,
    #[serde(default)]
    pub answers: Vec<TaskAnswer>,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskAnswer {
    pub question_id: String,
    pub question: String,
    pub answer: String,
}
/// A model may request review, but cannot grant itself another execution allowance.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecoveryAdvice {
    pub question: String,
    pub explanation: String,
    pub action: String,
    pub additional_seconds: u32,
    pub additional_tokens: u32,
}
impl TaskRecoveryAdvice {
    #[must_use]
    pub fn validate(&self) -> bool {
        let text = |value: &str| {
            !value.trim().is_empty()
                && value.len() <= 4096
                && value
                    .chars()
                    .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        };
        text(&self.question)
            && text(&self.explanation)
            && matches!(
                self.action.as_str(),
                "continue" | "repair_quality" | "replace_attempt"
            )
            && (1..=86_400).contains(&self.additional_seconds)
            && (1..=1_000_000).contains(&self.additional_tokens)
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskOutcome {
    pub state: String,
    pub safe_reason: String,
    pub patch: String,
    pub request_digest: String,
    pub response_id: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_advice: Option<TaskRecoveryAdvice>,
}
/// Prefer accepted coding output; otherwise retain the approved input patch across failed continuations.
#[must_use]
pub fn saved_patch<'a>(command: &'a TaskCommand, outcome: Option<&'a TaskOutcome>) -> &'a str {
    outcome.filter(|o| o.state == "completed").map_or_else(
        || {
            command
                .recovery
                .as_ref()
                .map_or("", |r| r.seed_patch.as_str())
        },
        |o| o.patch.as_str(),
    )
}
impl TaskOutcome {
    #[must_use]
    pub fn validate(&self) -> bool {
        matches!(self.state.as_str(), "completed" | "failed" | "uncertain")
            && matches!(
                self.safe_reason.as_str(),
                "" | "source_invalid"
                    | "source_context_limit"
                    | "runtime_unavailable"
                    | "provider_disabled"
                    | "provider_uncertain"
                    | "provider_output_invalid"
                    | "execution_interrupted"
                    | "execution_limit"
                    | "cancelled"
                    | "worker_question"
            )
            && self.recovery_advice.as_ref().is_none_or(|advice| {
                self.state == "failed" && self.safe_reason == "worker_question" && advice.validate()
            })
            && (self.safe_reason != "worker_question" || self.recovery_advice.is_some())
            && self.patch.len() <= MAX_PATCH
            && self
                .patch
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
            && self.request_digest.len() <= 71
            && self.response_id.len() <= 256
            && (self.state == "completed" || self.patch.is_empty())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskRun {
    pub command: TaskCommand,
    pub state: String,
    pub generation: u64,
    pub pod_uid: String,
    pub deadline_seconds: i64,
    pub provider_state: String,
    pub outcome: Option<TaskOutcome>,
    #[serde(default)]
    pub quality: Option<crate::task_quality::QualityOutcome>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SupervisorRequest {
    Poll,
    Observe {
        attempt_id: String,
        generation: u64,
        pod_uid: String,
    },
    Stopped {
        attempt_id: String,
        generation: u64,
        pod_uid: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerRequest {
    Input,
    Sending {
        request_digest: String,
    },
    Report {
        outcome: TaskOutcome,
    },
    QualityReport {
        outcome: crate::task_quality::QualityOutcome,
    },
    ProbeReport {
        results: Vec<ProbeResult>,
    },
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkerResponse {
    pub command: Option<TaskCommand>,
    pub source_pack: Vec<u8>,
    pub authorized: bool,
}
#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
/// Derive a scoped bearer; possession cannot mint another attempt/generation token.
#[must_use]
pub fn worker_token(authority: &[u8], attempt: &str, generation: u64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(authority)
        .unwrap_or_else(|_| unreachable!("HMAC accepts every key length"));
    mac.update(format!("ayni-task-worker-v1:{attempt}:{generation}").as_bytes());
    format!("{:x}", mac.finalize().into_bytes())
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn worker_questions_require_bounded_advice_and_cannot_claim_completion() {
        let advice = TaskRecoveryAdvice {
            question: "Which source?".into(),
            explanation: "Clarify the exact reviewed source.".into(),
            action: "continue".into(),
            additional_seconds: 300,
            additional_tokens: 4096,
        };
        let mut outcome = TaskOutcome {
            state: "failed".into(),
            safe_reason: "worker_question".into(),
            recovery_advice: Some(advice),
            ..Default::default()
        };
        assert!(outcome.validate());
        outcome.state = "completed".into();
        assert!(!outcome.validate());
        outcome.state = "failed".into();
        if let Some(advice) = &mut outcome.recovery_advice {
            advice.additional_tokens = 0;
        }
        assert!(!outcome.validate());
        outcome.recovery_advice = None;
        assert!(!outcome.validate());
    }
}

/// Exact reviewed read/write file selection. Empty retains the bounded full-tree policy.
#[must_use]
pub fn valid_source_paths(paths: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    paths.len() <= 64
        && paths
            .iter()
            .all(|path| readable_source_path(path) && seen.insert(path))
}

/// Never include credential files in model inputs, even for an older command
/// whose empty source selection would otherwise include the full checkout.
#[must_use]
pub fn readable_source_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && !path.chars().any(char::is_control)
        && !matches!(path, ".ayni.lock" | ".ayni.toml")
        && !path.contains('\\')
        && !credential_input(path)
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".." | ".git" | ".ayni"))
}

#[cfg(test)]
mod source_selection_tests {
    use super::{TaskCommand, valid_source_paths};

    #[test]
    fn provider_authority_blocks_credential_reads_in_legacy_commands() {
        let mut command = TaskCommand::default();
        for path in ["dev/.env", "secret.json", ".ssh/id_rsa", "path/token.pem"] {
            assert!(!command.can_read(path));
            command.source_paths = vec![path.into()];
            assert!(!command.can_read(path));
            assert!(!valid_source_paths(&command.source_paths));
            command.source_paths.clear();
        }
        assert!(command.can_read("Cargo.toml"));
    }
    #[test]
    fn source_paths_are_exact_bounded_and_exclude_protected_inputs() {
        assert!(valid_source_paths(&[]));
        assert!(valid_source_paths(&[
            "README.md".into(),
            "src/lib.rs".into()
        ]));
        for value in [
            "",
            "/root",
            "../file",
            "a/../file",
            "a//file",
            "./file",
            ".git/config",
            "a/.ayni/ledger",
            ".ayni.lock",
            ".ayni.toml",
            "a\\file",
            "a\nfile",
        ] {
            assert!(!valid_source_paths(&[value.into()]), "{value:?}");
        }
        assert!(!valid_source_paths(&["file".into(), "file".into()]));
        assert!(!valid_source_paths(
            &(0..65).map(|n| format!("file{n}")).collect::<Vec<_>>()
        ));
    }
}

#[cfg(test)]
mod transport_capacity_tests {
    use super::*;
    use crate::task_quality::{MAX_QUALITY_OUTCOME_BYTES, QualityOutcome};
    #[test]
    fn transport_envelopes_fit_both_maximum_retained_contexts() -> Result<(), serde_json::Error> {
        // Synthetic maximum-size encoded objects exercise transport capacity,
        // independently of the narrower semantic artifact validation rules.
        let mut command = TaskCommand::default();
        let size = serde_json::to_vec(&command)?.len();
        command.instructions = "x".repeat(MAX_TASK_COMMAND_BYTES - size);
        assert_eq!(serde_json::to_vec(&command)?.len(), MAX_TASK_COMMAND_BYTES);
        let mut quality = QualityOutcome::default();
        let size = serde_json::to_vec(&quality)?.len();
        quality.runtime_platform = "x".repeat(MAX_QUALITY_OUTCOME_BYTES - size);
        assert_eq!(
            serde_json::to_vec(&quality)?.len(),
            MAX_QUALITY_OUTCOME_BYTES
        );
        let request = WorkerRequest::QualityReport {
            outcome: quality.clone(),
        };
        assert!(serde_json::to_vec(&request)?.len() <= MAX_TASK_WORKER_REQUEST_BYTES);
        let run = TaskRun {
            command,
            state: "reporting".into(),
            generation: 1,
            pod_uid: "x".repeat(64),
            deadline_seconds: i64::MAX,
            provider_state: "settled".into(),
            quality: Some(quality),
            outcome: Some(TaskOutcome {
                state: "completed".into(),
                patch: "\\".repeat(MAX_PATCH),
                ..Default::default()
            }),
        };
        assert!(serde_json::to_vec(&run)?.len() <= MAX_TASK_SUPERVISOR_RESPONSE_BYTES);
        Ok(())
    }
}
