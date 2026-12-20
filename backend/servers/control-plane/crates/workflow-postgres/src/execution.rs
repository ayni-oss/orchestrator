//! Operator-authorized execution preparation, separate from admission and dispatch.
use crate::{StoreError, model::Timestamp, plans::TaskExecutionAllowance};
use serde::{Deserialize, Serialize};

// Match the byte limits in 019_task_preparation_bounds.sql after JSON escaping.
const MAX_INPUT_BYTES: usize = 16 * 1024;
const MAX_PREPARATION_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionInputs {
    pub repository: String,
    pub source_ref: String,
    pub source_commit: String,
    pub lock_digest: String,
    pub runtime_image: String,
    pub max_seconds: u32,
    pub max_tokens: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upstream_selections: Vec<UpstreamSelection>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpstreamSelection {
    pub task_id: String,
    pub attempt_id: String,
    pub commit_sha: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReviewedRuntime {
    pub repository_id: String,
    pub preparation_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskExecutionPreparation {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reviewed_goal_digest: String,
    pub command_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub inputs: ExecutionInputs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_runtime: Option<ReviewedRuntime>,
    pub blockers: Vec<String>,
    pub configuration_revision_id: String,
    pub conversation_revision: u64,
    pub resume_cursor: String,
    pub created_at: Timestamp,
}

#[derive(Debug, Eq, PartialEq)]
pub enum ReviewedTaskReceipt {
    /// The approved inputs are frozen and the attempt still needs its source pack.
    Pending(TaskExecutionPreparation),
    /// The preparation was blocked or its attempt already entered the run queue.
    Complete(TaskExecutionPreparation),
}

impl ExecutionInputs {
    // Initial preparation and confirmed recovery enforce separate allowance limits.
    pub(crate) fn encode(&self) -> Result<Vec<u8>, StoreError> {
        let bytes = serde_json::to_vec(self).map_err(|_| StoreError::CorruptState)?;
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(StoreError::Capacity("execution_input_bytes"));
        }
        Ok(bytes)
    }
}

impl TaskExecutionPreparation {
    pub(crate) fn encode(&self) -> Result<Vec<u8>, StoreError> {
        let bytes = serde_json::to_vec(self).map_err(|_| StoreError::CorruptState)?;
        if bytes.len() > MAX_PREPARATION_BYTES {
            return Err(StoreError::Capacity("task_preparation_bytes"));
        }
        Ok(bytes)
    }
}

/// Validate bounded operator evidence without interpreting Ayni lock contents.
///
/// # Errors
/// Rejects malformed source identities, runtime pins or excessive budgets.
pub fn validate_inputs(inputs: &ExecutionInputs) -> Result<(), StoreError> {
    for value in [
        &inputs.repository,
        &inputs.source_ref,
        &inputs.runtime_image,
    ] {
        if value.len() > 512 || value.chars().any(char::is_control) {
            return Err(StoreError::InvalidInput("execution_inputs"));
        }
    }
    if (!inputs.source_commit.is_empty() && !hex(&inputs.source_commit, 40))
        || (!inputs.lock_digest.is_empty() && !digest(&inputs.lock_digest))
        || (!inputs.runtime_image.is_empty()
            && !inputs
                .runtime_image
                .rsplit_once('@')
                .is_some_and(|(name, pin)| {
                    !name.is_empty()
                        && name.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"._/:-".contains(&b)
                        })
                        && digest(pin)
                }))
        || inputs.max_seconds > TaskExecutionAllowance::MAX_SECONDS
        || inputs.max_tokens > TaskExecutionAllowance::MAX_TOKENS
    {
        return Err(StoreError::InvalidInput("execution_inputs"));
    }
    if inputs.upstream_selections.len() > 31 {
        return Err(StoreError::Capacity("upstream_selections"));
    }
    let mut tasks = std::collections::BTreeSet::new();
    for selection in &inputs.upstream_selections {
        for value in [&selection.task_id, &selection.attempt_id] {
            if !uuid::Uuid::parse_str(value)
                .is_ok_and(|id| id.get_version_num() == 7 && id.to_string() == *value)
            {
                return Err(StoreError::InvalidInput("upstream_identity"));
            }
        }
        if !hex(&selection.commit_sha, 40) || !tasks.insert(&selection.task_id) {
            return Err(StoreError::InvalidInput("upstream_selection"));
        }
    }
    Ok(())
}
fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|value| hex(value, 64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximum_escaped_inputs_and_upstream_identities_fit_in_one_attempt() -> Result<(), StoreError>
    {
        let selection = || UpstreamSelection {
            task_id: uuid::Uuid::now_v7().to_string(),
            attempt_id: uuid::Uuid::now_v7().to_string(),
            commit_sha: "a".repeat(40),
        };
        let mut inputs = ExecutionInputs {
            repository: "\"".repeat(512),
            source_ref: "\\".repeat(512),
            source_commit: "b".repeat(40),
            lock_digest: format!("sha256:{}", "c".repeat(64)),
            runtime_image: format!("{}@sha256:{}", "r".repeat(440), "d".repeat(64)),
            max_seconds: 3600,
            max_tokens: 200_000,
            upstream_selections: (0..31).map(|_| selection()).collect(),
        };
        validate_inputs(&inputs)?;
        let encoded = inputs.encode()?;
        assert!(encoded.len() <= MAX_INPUT_BYTES);
        assert_eq!(
            serde_json::from_slice::<ExecutionInputs>(&encoded).ok(),
            Some(inputs.clone())
        );
        inputs.upstream_selections.push(selection());
        assert!(matches!(
            validate_inputs(&inputs),
            Err(StoreError::Capacity("upstream_selections"))
        ));
        inputs.repository = "a".repeat(MAX_INPUT_BYTES);
        assert!(matches!(
            inputs.encode(),
            Err(StoreError::Capacity("execution_input_bytes"))
        ));
        Ok(())
    }

    #[test]
    fn preparation_bound_includes_escaped_blockers_and_metadata() -> Result<(), StoreError> {
        let mut receipt = TaskExecutionPreparation {
            reviewed_goal_digest: String::new(),
            command_id: uuid::Uuid::now_v7().to_string(),
            task_id: uuid::Uuid::now_v7().to_string(),
            attempt_id: String::new(),
            inputs: ExecutionInputs::default(),
            reviewed_runtime: None,
            blockers: vec!["\"".repeat(1024)],
            configuration_revision_id: String::new(),
            conversation_revision: 1,
            resume_cursor: "cursor".into(),
            created_at: Timestamp {
                seconds: 1,
                nanos: 0,
            },
        };
        let remaining = MAX_PREPARATION_BYTES - receipt.encode()?.len();
        receipt.blockers[0].push_str(&"x".repeat(remaining));
        assert_eq!(receipt.encode()?.len(), MAX_PREPARATION_BYTES);
        receipt.blockers[0].push('x');
        assert!(matches!(
            receipt.encode(),
            Err(StoreError::Capacity("task_preparation_bytes"))
        ));
        Ok(())
    }

    #[test]
    fn rejects_mutable_runtime_names_and_unbounded_execution() {
        let mut inputs = ExecutionInputs::default();
        assert!(validate_inputs(&inputs).is_ok());
        inputs.runtime_image = "runtime:latest".into();
        assert!(validate_inputs(&inputs).is_err());
        inputs.runtime_image = format!("runtime@sha256:{}", "a".repeat(64));
        inputs.max_seconds = 3601;
        assert!(validate_inputs(&inputs).is_err());
        inputs.max_seconds = 3600;
        inputs.max_tokens = 200_001;
        assert!(validate_inputs(&inputs).is_err());
        inputs.max_tokens = 200_000;
        assert!(validate_inputs(&inputs).is_ok());
    }
}
