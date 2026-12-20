//! Reviewed Rust actions and the external verifier's bounded result contract.
use super::{digest, protected_input, valid_source_paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineeringGrant {
    pub read: Vec<String>,
    pub edit: Vec<String>,
    pub create: Vec<String>,
    pub delete: Vec<String>,
    pub commands: Vec<String>,
    pub checks: Vec<BehaviorProbe>,
    pub max_rounds: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BehaviorProbe {
    pub id: String,
    pub bin: String,
    pub args: Vec<String>,
    pub expected_stdout: String,
    pub expect_success: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeResult {
    pub id: String,
    pub state: String,
    pub exit_code: Option<i32>,
    pub stdout_digest: String,
}

impl ProbeResult {
    /// Evaluate only complete, bounded observations. Setup failures, signals and
    /// missing observations can never satisfy a case expecting rejection.
    #[must_use]
    pub fn evaluate(
        id: &str,
        exit: Option<i32>,
        stdout_digest: &str,
        probe: Option<&BehaviorProbe>,
    ) -> Self {
        let Some(code) = exit.filter(|code| matches!(code, 0..=124 | 128..=255)) else {
            return Self {
                id: id.into(),
                state: "blocked".into(),
                exit_code: None,
                stdout_digest: digest(&[]),
            };
        };
        let success = code == 0;
        let passed = probe.map_or(success, |p| {
            // Rust panics and shell-style signal exits are not normal input rejection.
            let status = if p.expect_success {
                success
            } else {
                matches!(code,1..=100 | 102..=124)
            };
            status && stdout_digest == digest(p.expected_stdout.as_bytes())
        });
        Self {
            id: id.into(),
            state: if passed { "passed" } else { "failed" }.into(),
            exit_code: Some(code),
            stdout_digest: stdout_digest.into(),
        }
    }
}

fn identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl BehaviorProbe {
    #[must_use]
    pub fn validate(&self) -> bool {
        identifier(&self.id)
            && identifier(&self.bin)
            && !matches!(self.id.as_str(), "cargo-test" | "cargo-build")
            && self.args.len() <= 16
            && self.args.iter().all(|a| !a.contains('\0'))
            && self.expected_stdout.len() <= 4096
            && !self.expected_stdout.contains('\0')
            && self.valid_profile()
    }

    fn valid_profile(&self) -> bool {
        let bounded = |args: &[String]| args.iter().all(|v| v.len() <= 256);
        match (self.bin.as_str(), self.args.as_slice()) {
            ("cargo-test-exact", [package, target, name]) => {
                identifier(package)
                    && valid_test_target(target)
                    && name.len() <= 256
                    && name.split("::").all(rust_name)
                    && self.expect_success
                    && self.expected_stdout == format!("test {name} ... ok\n")
            }
            ("rust-harness", [package, library, code, args @ ..]) => {
                identifier(package)
                    && rust_name(library)
                    && !code.trim().is_empty()
                    && code.len() <= 8192
                    && bounded(args)
            }
            ("cargo-test-exact" | "rust-harness", _) => false,
            (bin, args) => !bin.starts_with("__reviewed_") && bounded(args),
        }
    }
}

fn rust_name(value: &str) -> bool {
    identifier(value) && !value.contains('-') && !value.as_bytes()[0].is_ascii_digit()
}

fn valid_test_target(target: &str) -> bool {
    target == "lib"
        || matches!(target.split_once(':'), Some(("test"|"bin",name)) if identifier(name))
}

impl EngineeringGrant {
    #[must_use]
    pub fn validate(&self) -> bool {
        let writes = self
            .edit
            .iter()
            .chain(&self.create)
            .chain(&self.delete)
            .cloned()
            .collect::<Vec<_>>();
        let mut ids = BTreeSet::new();
        (1..=8).contains(&self.max_rounds)
            && valid_source_paths(&self.read)
            && self.read.len() + self.create.len() <= 64
            && (1..=16).contains(&writes.len())
            && valid_source_paths(&writes)
            && !writes.iter().any(|path| protected_input(path))
            && self
                .edit
                .iter()
                .chain(&self.delete)
                .all(|p| self.read.contains(p))
            && self.create.iter().all(|p| !self.read.contains(p))
            && self
                .commands
                .iter()
                .all(|cmd| matches!(cmd.as_str(), "cargo-test" | "cargo-build") && ids.insert(cmd))
            && (1..=16).contains(&self.checks.len())
            && self
                .checks
                .iter()
                .all(|p| p.validate() && ids.insert(&p.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_execution::{TaskCommand, TaskRecoveryCommand};

    #[test]
    fn provider_receives_permissions_without_verifier_inputs_or_answers() {
        let mut grant = EngineeringGrant {
            read: vec!["src/main.rs".into()],
            edit: vec!["src/main.rs".into()],
            commands: vec!["cargo-test".into()],
            max_rounds: 2,
            checks: vec![BehaviorProbe {
                id: "rounded".into(),
                bin: "sandbox".into(),
                args: vec!["hidden-argument".into()],
                expected_stdout: "hidden-answer".into(),
                expect_success: true,
            }],
            ..Default::default()
        };
        assert!(grant.validate());
        let command = TaskCommand {
            engineering: Some(grant.clone()),
            recovery: Some(TaskRecoveryCommand {
                explanation: "Repair rounded after exit 0".into(),
                quality_artifact: "hidden-artifact".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let context = command.coding_context(&[]).to_string();
        assert!(context.contains("cargo-test"));
        assert!(context.contains("Repair rounded after exit 0"));
        assert!(!context.contains("hidden-"));
        grant.commands.push("cargo-test".into());
        assert!(!grant.validate());
        grant.commands.clear();
        grant.create.push("src/main.rs".into());
        assert!(!grant.validate());
        grant.create[0] = "Cargo.toml".into();
        assert!(!grant.validate());
        grant.create[0] = "tests/round.rs".into();
        grant.checks[0].bin = "../bin".into();
        assert!(!grant.validate());
    }

    #[test]
    fn external_profiles_reject_ambiguous_test_filters_or_executable_paths() {
        let mut exact = BehaviorProbe {
            id: "one".into(),
            bin: "cargo-test-exact".into(),
            expect_success: true,
            args: vec!["package".into(), "bin:tool".into(), "tests::one".into()],
            expected_stdout: "test tests::one ... ok\n".into(),
        };
        assert!(exact.validate());
        for invalid in ["--all", "lib:wrong", "test:../escape", "bin:--help"] {
            exact.args[1] = invalid.into();
            assert!(!exact.validate());
        }
        exact.args[1] = "test:suite".into();
        assert!(exact.validate());
        exact.args[2] = "tests::filter".into();
        assert!(!exact.validate());
        let mut harness = BehaviorProbe {
            id: "external".into(),
            bin: "rust-harness".into(),
            args: vec![
                "example-lib".into(),
                "example_lib".into(),
                "fn main() {}".into(),
            ],
            expect_success: true,
            ..Default::default()
        };
        assert!(harness.validate());
        for invalid in [
            "../path",
            "-flag",
            "dependency=elsewhere",
            "bad-name",
            "3lib",
        ] {
            harness.args[1] = invalid.into();
            assert!(!harness.validate());
        }
        harness.args[1] = "example_lib".into();
        harness.args[2] = "x".repeat(8193);
        assert!(!harness.validate());
    }

    #[test]
    fn older_task_commands_keep_their_serialized_form() -> serde_json::Result<()> {
        let bytes = serde_json::to_string(&TaskCommand::default())?;
        assert!(!bytes.contains("engineering"));
        let retained: TaskCommand = serde_json::from_str(&bytes)?;
        assert!(retained.engineering.is_none());
        assert_eq!(serde_json::to_string(&retained)?, bytes);
        Ok(())
    }
}
