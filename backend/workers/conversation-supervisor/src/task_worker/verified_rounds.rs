//! Exercise the scoped worker against a local, dependency-free Rust fixture.
//! This deliberately uses no provider, Kubernetes installation or project checkout.
use super::{Inputs, Observations, Result, commands, profiles, results};
use crate::{Worker, execute, quality};
use ayni_orchestrator_conversation_supervisor::task_files::{self, git};
use ayni_orchestrator_events::task_execution::{
    BehaviorProbe, EngineeringGrant, TaskCommand, TaskRecoveryCommand, digest,
};
use std::{fs, path::Path, time::Duration};

const SOURCE: &str = r#"
fn run(mut arguments: impl Iterator<Item=String>) -> Result<String,String> {
    let command = arguments.next().ok_or_else(usage)?;
    match command.as_str() {
        "version" => Ok("1".into()),
        _ => Err(usage()),
    }
}
fn usage()->String { "usage".to_owned() }
fn main() {
    match run(std::env::args().skip(1)) {
        Ok(v) => println!("{v}"),
        Err(_) => std::process::exit(1),
    }
}
"#;

fn case(id: &str, a: &str, b: &str, expected: &str) -> BehaviorProbe {
    BehaviorProbe {
        id: id.into(),
        bin: "math-validation".into(),
        args: vec!["ceil-div".into(), a.into(), b.into()],
        expected_stdout: expected.into(),
        expect_success: b != "0",
    }
}

fn fixture() -> Result<(TaskCommand, Vec<u8>)> {
    let original = tempfile::tempdir()?;
    let root = original.path();
    git(root, &["init", "--initial-branch=main"], None)?;
    fs::create_dir(root.join("src"))?;
    fs::write(root.join("src/main.rs"), SOURCE)?;
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname=\"math-validation\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n",
    )?;
    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = \"math-validation\"\nversion = \"0.1.0\"\n",
    )?;
    fs::write(root.join(".ayni.lock"), "fixture")?;
    git(root, &["add", "."], None)?;
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "fixture",
        ],
        None,
    )?;
    let commit = String::from_utf8(git(root, &["rev-parse", "HEAD"], None)?)?;
    let ids = git(
        root,
        &["rev-list", "--objects", "--no-object-names", "HEAD"],
        None,
    )?;
    let pack = git(root, &["pack-objects", "--stdout"], Some(&ids))?;
    let command = TaskCommand {
        attempt_id: "one".into(),
        objective: "Task ceil-div verification fixture".into(),
        provider: "scripted".into(),
        source_commit: commit.trim().into(),
        source_pack_digest: digest(&pack),
        lock_digest: digest(b"fixture"),
        source_paths: vec!["src/main.rs".into()],
        engineering: Some(EngineeringGrant {
            read: vec!["src/main.rs".into()],
            edit: vec!["src/main.rs".into()],
            create: vec!["tests/ceil_div.rs".into()],
            delete: Vec::new(),
            commands: vec!["cargo-build".into(), "cargo-test".into()],
            checks: vec![
                case("round", "7", "3", "3\n"),
                case("exact", "6", "3", "2\n"),
                case("zero", "0", "5", "0\n"),
                case("max", "18446744073709551615", "2", "9223372036854775808\n"),
                case("reject-zero", "1", "0", ""),
            ],
            max_rounds: 2,
        }),
        ..Default::default()
    };
    Ok((command, pack))
}

fn inspect(root: &Path, grant: &EngineeringGrant) -> Result<Observations> {
    assert!(grant.validate());
    let target = tempfile::tempdir()?;
    let binaries = tempfile::tempdir()?;
    let snapshot = quality::tree_digest(root)?;
    let inputs = Inputs::from(grant);
    inputs.prepare_harnesses(binaries.path())?;
    let observed = profiles::verify(&inputs, target.path(), binaries.path(), |args| {
        let mut command = commands::command(
            args,
            target.path(),
            binaries.path(),
            commands::Tools::Fixture,
        )?;
        command.current_dir(root);
        let output = ayni_orchestrator_execution::process::run_blocking(
            command,
            Duration::from_secs(60),
            65536,
        )?;
        assert!(!output.exceeded);
        assert_eq!(output.outcome, "exited");
        if args[0] != "invoke" {
            assert!(
                output.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok(profiles::observation(
            args,
            output.status.code(),
            std::str::from_utf8(&output.stdout)?,
        ))
    })?;
    assert_eq!(snapshot, quality::tree_digest(root)?);
    Ok(observed)
}

fn round(c: &TaskCommand, pack: &[u8]) -> Result<(String, Observations)> {
    let coding = tempfile::tempdir()?;
    let worker = Worker {
        http: reqwest::Client::new(),
        url: String::new(),
        token: String::new(),
        uid: String::new(),
        root: coding.path().join("ledger"),
        source: coding.path().join("source"),
    };
    let grant = c.engineering.as_ref().ok_or("missing scope")?;
    task_files::checkout_for_coding(&worker.source, pack, c)?;
    let outcome = execute::scripted_round(&worker, c)?;
    assert!(outcome.validate());
    let sealed = tempfile::tempdir()?;
    task_files::checkout(sealed.path(), pack, c)?;
    quality::apply_patch(sealed.path(), &outcome.patch)?;
    task_files::engineering::verify(sealed.path(), grant)?;
    Ok((outcome.patch, inspect(sealed.path(), grant)?))
}

#[test]
fn publication_fixture_independently_checks_the_created_file() -> Result {
    use ayni_orchestrator_events::task_execution::SCRIPTED_PUBLICATION_GRANT;
    let pack = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../dev/fixtures/task-quality/source.pack"
    ));
    let source: serde_json::Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../dev/fixtures/task-quality/source.json"
    )))?;
    let grant: EngineeringGrant = serde_json::from_str(SCRIPTED_PUBLICATION_GRANT)?;
    let mut command = TaskCommand {
        attempt_id: "one".into(),
        objective: "Produce the deterministic fixture file".into(),
        repository: "https://github.com/fixture/repo.git".into(),
        provider: "scripted".into(),
        source_commit: source["source_commit"].as_str().ok_or("commit")?.into(),
        source_pack_digest: digest(pack),
        lock_digest: source["lock_digest"].as_str().ok_or("lock")?.into(),
        source_paths: grant.read.clone(),
        engineering: Some(grant.clone()),
        ..Default::default()
    };
    let (patch, observed) = round(&command, pack)?;
    assert!(patch.contains("+Task execution fixture completed."));
    let checks = results(&grant, &observed);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].state, "passed");
    command.engineering.as_mut().ok_or("grant")?.checks[0]
        .expected_stdout
        .clear();
    assert!(round(&command, pack).is_err());
    Ok(())
}

#[test]
fn green_agent_tests_do_not_mask_wrong_answer_and_repair_rechecks_the_whole_suite() -> Result {
    let (mut command, pack) = fixture()?;
    let grant = command.engineering.as_ref().ok_or("missing scope")?;
    let (wrong, observed) = round(&command, &pack)?;
    let failed = results(grant, &observed);
    assert_eq!(
        failed.iter().map(|r| r.state.as_str()).collect::<Vec<_>>(),
        [
            "passed", "passed", "failed", "passed", "passed", "failed", "passed"
        ]
    );
    assert_eq!(failed[2].stdout_digest, digest(b"2\n"));
    command.attempt_id = "two".into();
    command.recovery = Some(TaskRecoveryCommand {
        parent_attempt_id: "one".into(),
        seed_patch_digest: digest(wrong.as_bytes()),
        seed_patch: wrong.clone(),
        explanation: "Repair round and max".into(),
        ..Default::default()
    });
    let (correct, verified) = round(&command, &pack)?;
    assert_ne!(correct, wrong);
    assert!(correct.contains("tests/ceil_div.rs"));
    assert!(correct.contains("a.div_ceil(b)"));
    let passed = results(grant, &verified);
    assert!(passed.iter().all(|r| r.state == "passed"));
    assert_eq!(passed[2].stdout_digest, digest(b"3\n"));
    assert_eq!(passed[4].stdout_digest, digest(b"0\n"));
    assert_eq!(passed[6].exit_code, Some(1));
    assert_eq!(passed[6].stdout_digest, digest(&[]));
    assert_eq!(failed[2].state, "failed");
    Ok(())
}

fn exact(id: &str) -> BehaviorProbe {
    let name = format!("tests::{id}");
    BehaviorProbe {
        id: id.into(),
        bin: "cargo-test-exact".into(),
        args: vec!["math-validation".into(), "lib".into(), name.clone()],
        expected_stdout: format!("test {name} ... ok\n"),
        expect_success: true,
    }
}

#[test]
fn reviewed_external_harness_checks_public_behavior_and_requires_actual_test_execution() -> Result {
    let (command, pack) = fixture()?;
    let checkout = tempfile::tempdir()?;
    let root = checkout.path();
    task_files::checkout(root, &pack, &command)?;
    fs::write(
        root.join("src/lib.rs"),
        r#"
pub fn parse(input:&str)->bool {matches!(input.trim().to_ascii_lowercase().as_str(),"node"|"javascript"|"nodejs"|"typescript")}
#[cfg(test)]
mod tests {
    #[test] fn parses_node_aliases(){assert!(super::parse("node"));}
    #[test] #[ignore] fn skipped(){panic!("skipped");}
}
"#,
    )?;
    let source = r#"
fn main(){
    for arg in std::env::args().skip(1) {println!("{}",math_validation::parse(&arg));}
}
"#;
    let harness = BehaviorProbe {
        id: "external".into(),
        bin: "rust-harness".into(),
        args: vec![
            "math-validation".into(),
            "math_validation".into(),
            source.into(),
            " NodeJS ".into(),
            "TypeScript".into(),
            "Node".into(),
            "javascript".into(),
            "unsupported".into(),
        ],
        expected_stdout: "true\ntrue\ntrue\ntrue\nfalse\n".into(),
        expect_success: true,
    };
    let grant = EngineeringGrant {
        read: vec!["src/lib.rs".into()],
        edit: vec!["src/lib.rs".into()],
        commands: vec!["cargo-build".into()],
        checks: vec![
            harness,
            exact("parses_node_aliases"),
            exact("missing"),
            exact("skipped"),
        ],
        max_rounds: 1,
        ..Default::default()
    };
    let observed = inspect(root, &grant)?;
    let checks = results(&grant, &observed);
    assert_eq!(
        checks.iter().map(|r| r.state.as_str()).collect::<Vec<_>>(),
        ["passed", "passed", "passed", "failed", "failed"]
    );
    assert_eq!(checks[3].exit_code, Some(0));
    assert_eq!(checks[4].exit_code, Some(0));
    Ok(())
}
