//! Strict, bounded provider-authored drafts. Parsing conveys no acceptance authority.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_PLAN_BYTES: usize = 32_768;
pub const MAX_PROPOSAL_BYTES: usize = 40_960;

/// Proposed limits for the initial task attempt. Recovery requires its own approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskExecutionAllowance {
    pub max_seconds: u32,
    pub max_tokens: u32,
}

impl TaskExecutionAllowance {
    pub const MAX_SECONDS: u32 = 3_600;
    pub const MAX_TOKENS: u32 = 200_000;

    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.max_seconds > 0
            && self.max_seconds <= Self::MAX_SECONDS
            && self.max_tokens > 0
            && self.max_tokens <= Self::MAX_TOKENS
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposalContent {
    pub content: PlanContent,
    pub assumptions: Vec<String>,
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanContent {
    pub title: String,
    pub objective: String,
    pub scope: String,
    pub out_of_scope: String,
    pub constraints: Vec<String>,
    pub unresolved_questions: Vec<String>,
    pub tasks: Vec<PlanTaskSpecification>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanTaskSpecification {
    pub key: String,
    pub objective: String,
    pub scope: String,
    pub out_of_scope: String,
    pub acceptance_criteria: Vec<String>,
    pub repository: String,
    pub source_ref: String,
    pub execution_limits: String,
    pub unresolved_inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowance: Option<TaskExecutionAllowance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engineering: Option<crate::task_execution::EngineeringGrant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judgment_ids: Vec<String>,
}

fn text(value: &str, max: usize, required: bool) -> Result<(), &'static str> {
    if value.len() > max || value.contains('\0') || (required && value.trim().is_empty()) {
        return Err("plan_content");
    }
    Ok(())
}

fn items(values: &[String]) -> Result<(), &'static str> {
    if values.len() > 16 {
        return Err("plan_items");
    }
    for value in values {
        text(value, 2048, true)?;
    }
    Ok(())
}

/// Validate complete typed content and encode the canonical stored representation.
///
/// # Errors
/// Rejects malformed, duplicate, oversized or unbounded content without truncation.
pub fn canonical_content(content: &PlanContent) -> Result<Vec<u8>, &'static str> {
    text(&content.title, 256, true)?;
    if content.title.trim() != content.title {
        return Err("plan_title");
    }
    text(&content.objective, 4096, true)?;
    text(&content.scope, 4096, true)?;
    text(&content.out_of_scope, 4096, false)?;
    items(&content.constraints)?;
    items(&content.unresolved_questions)?;
    validate_tasks(&content.tasks)?;
    let bytes = serde_json::to_vec(content).map_err(|_| "plan_encoding")?;
    if bytes.len() > MAX_PLAN_BYTES {
        return Err("plan_bytes");
    }
    Ok(bytes)
}

fn validate_tasks(tasks: &[PlanTaskSpecification]) -> Result<(), &'static str> {
    if tasks.len() > 32 {
        return Err("plan_tasks");
    }
    let mut keys = BTreeSet::new();
    for task in tasks {
        if task.key.is_empty()
            || task.key.len() > 64
            || !task
                .key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || !keys.insert(&task.key)
        {
            return Err("plan_task_key");
        }
        text(&task.objective, 4096, true)?;
        text(&task.scope, 4096, true)?;
        text(&task.out_of_scope, 4096, false)?;
        text(&task.repository, 1024, false)?;
        text(&task.source_ref, 256, false)?;
        text(&task.execution_limits, 2048, false)?;
        if task.allowance.is_some_and(|limits| !limits.is_valid()) {
            return Err("task_allowance");
        }
        items(&task.acceptance_criteria)?;
        validate_engineering(
            task.engineering.as_ref(),
            &task.source_paths,
            task.allowance.is_some(),
            task.acceptance_criteria.len(),
            &task.judgment_ids,
        )?;
        items(&task.unresolved_inputs)?;
        if !crate::task_execution::valid_source_paths(&task.source_paths) {
            return Err("task_source_paths");
        }
    }
    validate_graph(tasks, &keys)
}

/// Apply the same review boundaries to operator and provider proposals.
/// # Errors
/// Returns the field that prevents a proposal from being reviewed.
pub fn validate_engineering(
    grant: Option<&crate::task_execution::EngineeringGrant>,
    paths: &[String],
    has_allowance: bool,
    criteria: usize,
    judgment_ids: &[String],
) -> Result<(), &'static str> {
    let Some(grant) = grant else {
        return if judgment_ids.is_empty() {
            Ok(())
        } else {
            Err("judgment_ids")
        };
    };
    if !grant.validate()
        || grant.read != paths
        || grant.read.is_empty()
        || !has_allowance
        || grant.checks.len() + judgment_ids.len() != criteria
    {
        return Err("engineering_grant");
    }
    let mut ids: BTreeSet<_> = grant
        .checks
        .iter()
        .map(|p| &p.id)
        .chain(&grant.commands)
        .collect();
    for id in judgment_ids {
        if !(1..=64).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !ids.insert(id)
        {
            return Err("judgment_ids");
        }
    }
    Ok(())
}

fn validate_graph(
    tasks: &[PlanTaskSpecification],
    keys: &BTreeSet<&String>,
) -> Result<(), &'static str> {
    // Reject missing edges, duplicate edges, self-dependencies and cycles before review.
    let mut resolved = BTreeSet::new();
    for task in tasks {
        let mut dependencies = BTreeSet::new();
        if task.depends_on.len() > 31
            || task
                .depends_on
                .iter()
                .any(|key| key == &task.key || !keys.contains(key) || !dependencies.insert(key))
        {
            return Err("plan_task_dependency");
        }
    }
    loop {
        let before = resolved.len();
        for task in tasks {
            if task.depends_on.iter().all(|key| resolved.contains(key)) {
                resolved.insert(&task.key);
            }
        }
        if resolved.len() == tasks.len() {
            break;
        }
        if resolved.len() == before {
            return Err("plan_task_dependency");
        }
    }
    Ok(())
}

/// Validate a complete provider draft without truncation or extracting prose.
///
/// # Errors
/// Rejects unknown/missing fields, malformed JSON, duplicate keys and excess bounds.
pub fn validate_proposal(bytes: &[u8]) -> Result<ProposalContent, &'static str> {
    if bytes.len() > MAX_PROPOSAL_BYTES {
        return Err("proposal_bytes");
    }
    let proposal: ProposalContent = serde_json::from_slice(bytes).map_err(|_| "proposal_shape")?;
    canonical_content(&proposal.content)?;
    items(&proposal.assumptions)?;
    items(&proposal.evidence)?;
    Ok(proposal)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "contract fixtures fail immediately")]
mod tests {
    use super::*;
    use serde_json::json;

    fn proposal() -> serde_json::Value {
        json!({"content":{"title":"Bounded draft","objective":"Define work","scope":"This project","out_of_scope":"Deployment","constraints":[],"unresolved_questions":["Which source revision?"],"tasks":[]},"assumptions":["Source is unverified"],"evidence":["Originating conversation supplied the objective"]})
    }

    #[test]
    fn task_allowances_are_optional_bounded_pairs() {
        let mut draft = proposal();
        draft["content"]["tasks"] = json!([{
            "key":"task", "objective":"Change", "scope":"One file", "out_of_scope":"",
            "acceptance_criteria":[], "repository":"", "source_ref":"",
            "execution_limits":"", "unresolved_inputs":[], "source_paths":[], "depends_on":[]
        }]);
        let parse =
            |value: &serde_json::Value| validate_proposal(&serde_json::to_vec(value).unwrap());
        let original = parse(&draft).unwrap();
        draft["content"]["tasks"][0]["allowance"] = serde_json::Value::Null;
        assert_eq!(parse(&draft).unwrap(), original);
        for invalid in [
            json!({"max_seconds":90}),
            json!({"max_tokens":500}),
            json!({"max_seconds":0, "max_tokens":100}),
            json!({"max_seconds":1, "max_tokens":200_001}),
            json!({"max_seconds":3601, "max_tokens":1}),
            json!({"max_seconds":1, "max_tokens":0}),
            json!({"max_seconds":1, "max_tokens":1, "approved":true}),
        ] {
            draft["content"]["tasks"][0]["allowance"] = invalid;
            assert!(parse(&draft).is_err());
        }
        let allowance = TaskExecutionAllowance {
            max_seconds: 3_600,
            max_tokens: 200_000,
        };
        draft["content"]["tasks"][0]["allowance"] = json!(allowance);
        assert_eq!(
            parse(&draft).unwrap().content.tasks[0].allowance,
            Some(allowance)
        );
    }

    #[test]
    fn engineering_proposals_bind_paths_criteria_commands_and_limits() {
        let mut draft = proposal();
        draft["content"]["tasks"] = json!([{
            "key":"task", "objective":"Add a command", "scope":"Rust CLI", "out_of_scope":"",
            "acceptance_criteria":["Command prints help","Check copy"],"repository":"https://github.com/example/project.git",
            "source_ref":"refs/heads/main","execution_limits":"","unresolved_inputs":[],
            "source_paths":["src/main.rs"],"allowance":{"max_seconds":1200,"max_tokens":10240},
            "engineering":{"read":["src/main.rs"],"edit":["src/main.rs"],"create":["src/help.rs"],"delete":[],
                "commands":["cargo-test"],"checks":[{"id":"help","bin":"example","args":["--help"],"expected_stdout":"usage\n","expect_success":true}],"max_rounds":3},
            "judgment_ids":["copy"]
        }]);
        let parse =
            |value: &serde_json::Value| validate_proposal(&serde_json::to_vec(value).unwrap());
        let approved_shape = parse(&draft).unwrap();
        assert_eq!(
            approved_shape.content.tasks[0]
                .engineering
                .as_ref()
                .unwrap()
                .create,
            ["src/help.rs"]
        );
        for (path, bad) in [
            ("engineering/max_rounds", json!(0)),
            ("engineering/commands", json!(["shell"])),
            ("engineering/edit", json!(["src/other.rs"])),
            ("engineering/create", json!(["Cargo.toml"])),
            ("engineering/read", json!(["src/other.rs"])),
            ("engineering/checks", json!([])),
            ("source_paths", json!([])),
            ("judgment_ids", json!(["help"])),
            ("judgment_ids", json!([])),
            ("allowance", serde_json::Value::Null),
            ("engineering", serde_json::Value::Null),
        ] {
            let mut invalid = draft.clone();
            *invalid
                .pointer_mut(&format!("/content/tasks/0/{path}"))
                .unwrap() = bad;
            assert!(parse(&invalid).is_err(), "accepted {path}");
        }
    }

    #[test]
    fn strict_shape_excludes_scope_selection_and_approval() {
        let original = proposal();
        assert!(validate_proposal(&serde_json::to_vec(&original).unwrap()).is_ok());
        for field in ["conversation_id", "plan_id", "approved"] {
            let mut invalid = original.clone();
            invalid[field] = json!("foreign");
            assert!(validate_proposal(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }
        let mut missing = original.clone();
        missing.as_object_mut().unwrap().remove("assumptions");
        assert!(validate_proposal(&serde_json::to_vec(&missing).unwrap()).is_err());
        let mut wrong = original;
        wrong["content"]["tasks"] = json!([{"key":"task"}]);
        assert!(validate_proposal(&serde_json::to_vec(&wrong).unwrap()).is_err());
    }

    #[test]
    fn utf8_content_wrapper_and_item_limits_reject_without_truncation() {
        let mut draft = proposal();
        draft["content"]["constraints"] = json!(vec!["é".repeat(1024); 16]);
        assert!(validate_proposal(&serde_json::to_vec(&draft).unwrap()).is_err());
        draft = proposal();
        draft["assumptions"] = json!([" "]);
        assert!(validate_proposal(&serde_json::to_vec(&draft).unwrap()).is_err());
        draft["assumptions"] = json!(vec!["Evidence"; 17]);
        assert!(validate_proposal(&serde_json::to_vec(&draft).unwrap()).is_err());
        assert_eq!(
            validate_proposal(&vec![b' '; MAX_PROPOSAL_BYTES + 1]),
            Err("proposal_bytes")
        );
        let duplicate = br#"{"content":{"title":"a","title":"b","objective":"goal","scope":"scope","out_of_scope":"","constraints":[],"unresolved_questions":[],"tasks":[]},"assumptions":[],"evidence":[]}"#;
        assert!(validate_proposal(duplicate).is_err());
    }
}
