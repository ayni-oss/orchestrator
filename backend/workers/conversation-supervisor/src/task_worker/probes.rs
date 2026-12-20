//! External command checks. Only the trusted collector sees expected answers.
//! Untrusted project processes run under the same jail as managed quality.
#[cfg(any(test, target_os = "linux"))]
#[path = "verification_commands.rs"]
mod commands;
#[path = "verifier_profiles.rs"]
mod profiles;
use profiles::Inputs;
#[cfg(test)]
#[path = "verified_rounds.rs"]
mod verified_rounds;
#[path = "verifier_inputs.rs"]
mod verifier_inputs;
use super::{
    FROZEN, Frozen, PRIVATE, Result, RuntimeResult, SOURCE, Worker, capture,
    prepare_cache_directories, read, tree_digest, write,
};
use ayni_orchestrator_events::{
    task_execution::{BehaviorProbe, EngineeringGrant, ProbeResult, WorkerRequest, digest},
    task_quality::QualityOutcome,
};
use serde::{Deserialize, Serialize};
use std::{fs, os::unix::fs::PermissionsExt as _, path::Path, time::Duration};

pub(super) fn prepare(root: &Path, grant: &EngineeringGrant) -> Result {
    if !grant.validate() {
        return Err("invalid engineering grant".into());
    }
    let artifacts = root.join("probe-artifacts");
    fs::create_dir_all(&artifacts)?;
    fs::set_permissions(artifacts, fs::Permissions::from_mode(0o777))?;
    let programs = root.join("programs");
    fs::create_dir_all(&programs)?;
    // The launcher shares group 10001 with the trusted freezer. The only
    // access for the unprivileged project UID is read and execute.
    fs::set_permissions(&programs, fs::Permissions::from_mode(0o775))?;
    let inputs = Inputs::from(grant);
    inputs.prepare_harnesses(&programs)?;
    write(root.join("runtime/probe-inputs.json"), &inputs)
}

pub(super) fn seal(fingerprint: &str) -> Result {
    verifier_inputs::markers(
        Path::new("/prepared-artifacts"),
        Path::new("/probe-artifacts"),
        fingerprint,
    )
}

#[derive(Default, Serialize, Deserialize)]
struct Output {
    exit: Option<i32>,
    digest: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Observations {
    build: Output,
    test: Output,
    probes: Vec<Output>,
}

fn run(index: usize, args: &[String]) -> Result<Output> {
    let mut result = RuntimeResult::default();
    capture(&format!("probe-{index}"), args, &mut result)?;
    Ok(profiles::observation(
        args,
        result.exit_code,
        &result.stdout,
    ))
}

pub fn launch() -> Result {
    let frozen: Frozen = read(Path::new(FROZEN).join("manifest.json"))?;
    if frozen.result.state == "blocked" {
        return Ok(());
    }
    let root = Path::new(PRIVATE);
    let dir = fs::symlink_metadata(root)?;
    if !dir.is_dir() || dir.permissions().mode() & 7 != 0 {
        return Err("verifier evidence directory is not private".into());
    }
    let output = root.join("probes.json");
    if output.exists() {
        return Ok(());
    }
    let marker = root.join("probes.started");
    // Never replay an interrupted command. A missing result blocks acceptance.
    if marker.exists() || tree_digest(Path::new(SOURCE))? != frozen.result.validation_input_digest {
        return write(output, &Observations::default());
    }
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(marker)?
        .sync_all()?;
    fs::File::open(root)?.sync_all()?;
    prepare_cache_directories()?;
    let inputs: Inputs = read(root.join("probe-inputs.json"))?;
    let mut index = 0;
    let observed = profiles::verify(
        &inputs,
        Path::new("/tmp/target"),
        Path::new("/verified-programs"),
        |args| {
            index += 1;
            run(index, args)
        },
    )?;
    if tree_digest(Path::new(SOURCE))? != frozen.result.validation_input_digest {
        return write(output, &Observations::default());
    }
    write(output, &observed)
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn child_command(args: &[String]) -> Result<std::process::Command> {
    commands::command(
        args,
        Path::new("/tmp/target"),
        Path::new("/verified-programs"),
        commands::Tools::Certified,
    )
}

fn assess(id: &str, observed: Option<&Output>, probe: Option<&BehaviorProbe>) -> ProbeResult {
    let missing = Output::default();
    let output = observed.unwrap_or(&missing);
    ProbeResult::evaluate(id, output.exit, &output.digest, probe)
}

fn results(grant: &EngineeringGrant, observed: &Observations) -> Vec<ProbeResult> {
    let commands = grant.commands.iter().map(|name| {
        let output = if name == "cargo-test" {
            &observed.test
        } else {
            &observed.build
        };
        assess(name, Some(output), None)
    });
    let probes = grant.checks.iter().enumerate().map(|(index, check)| {
        let output = observed
            .probes
            .get(index)
            .filter(|_| observed.build.exit == Some(0));
        assess(&check.id, output, Some(check))
    });
    commands.chain(probes).collect()
}

pub(super) async fn report(
    worker: &Worker,
    grant: &EngineeringGrant,
    quality: &QualityOutcome,
) -> Result {
    let observations = if quality.state == "blocked" {
        Observations::default()
    } else {
        read(Path::new(PRIVATE).join("probes.json"))?
    };
    let request = WorkerRequest::ProbeReport {
        results: results(grant, &observations),
    };
    for _ in 0..30 {
        if worker
            .call(&request)
            .await
            .is_ok_and(|response| response.authorized)
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err("candidate evidence awaits application acceptance".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_external_case_blocks_an_otherwise_green_candidate_until_a_fresh_result() {
        let check = BehaviorProbe {
            id: "rounded".into(),
            bin: "math-validation".into(),
            args: vec!["ceil-div".into(), "7".into(), "3".into()],
            expected_stdout: "3\n".into(),
            expect_success: true,
        };
        let grant = EngineeringGrant {
            checks: vec![check],
            commands: vec!["cargo-test".into()],
            ..Default::default()
        };
        let prepared = Inputs::from(&grant);
        assert_eq!(
            prepared.probes[0],
            ["invoke", "math-validation", "ceil-div", "7", "3"]
        );
        let passed = || Output {
            exit: Some(0),
            digest: digest(&[]),
        };
        let mut observed = Observations {
            build: passed(),
            test: passed(),
            probes: vec![Output {
                exit: Some(0),
                digest: digest(b"2\n"),
            }],
        };
        let previous = results(&grant, &observed);
        assert_eq!(previous[0].state, "passed");
        assert_eq!(previous[1].state, "failed");
        observed.probes[0].digest = digest(b"3\n");
        assert_eq!(results(&grant, &observed)[1].state, "passed");
        observed.build.exit = None;
        assert_eq!(results(&grant, &observed)[1].state, "blocked");
        assert_eq!(previous[1].state, "failed");
    }

    #[test]
    fn verifier_failure_cannot_satisfy_an_expected_rejection() {
        let check = BehaviorProbe {
            id: "zero".into(),
            expect_success: false,
            ..Default::default()
        };
        for exit in [None, Some(-1), Some(125), Some(126), Some(127), Some(256)] {
            let output = Output {
                exit,
                digest: digest(&[]),
            };
            assert_eq!(assess("zero", Some(&output), Some(&check)).state, "blocked");
        }
        let rejected = Output {
            exit: Some(2),
            digest: digest(&[]),
        };
        assert_eq!(
            assess("zero", Some(&rejected), Some(&check)).state,
            "passed"
        );
        for code in [101, 128, 137, 255] {
            let crashed = Output {
                exit: Some(code),
                digest: digest(&[]),
            };
            assert_eq!(assess("zero", Some(&crashed), Some(&check)).state, "failed");
        }
        assert!(child_command(&["sh".into(), "-c".into(), "echo".into()]).is_err());
        assert!(child_command(&["invoke".into(), "../outside".into()]).is_err());
    }
}
