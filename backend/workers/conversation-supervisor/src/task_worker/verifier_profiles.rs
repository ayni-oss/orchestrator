//! A reviewed profile is translated into a fixed sequence of argument lists.
//! Inputs contain no reference output, grant, task authority or model credentials.
use super::{EngineeringGrant, Observations, Output, Result, digest, verifier_inputs};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Serialize, Deserialize)]
struct Harness {
    name: String,
    library: String,
    source: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Inputs {
    test: bool,
    build: Vec<Vec<String>>,
    harnesses: Vec<Harness>,
    pub(super) probes: Vec<Vec<String>>,
}

impl From<&EngineeringGrant> for Inputs {
    fn from(grant: &EngineeringGrant) -> Self {
        let mut bins = BTreeSet::new();
        let mut libraries = BTreeSet::new();
        let mut packages = BTreeSet::new();
        let mut harnesses = Vec::new();
        let mut probes = Vec::new();
        for (index, check) in grant.checks.iter().enumerate() {
            let mut invocation = vec!["invoke".into()];
            let parameters = match (check.bin.as_str(), check.args.as_slice()) {
                ("cargo-test-exact", [package, _, _]) => {
                    packages.insert(package.clone());
                    invocation[0] = "cargo-test-exact".into();
                    &check.args[..]
                }
                ("rust-harness", [package, library, source, args @ ..]) => {
                    let name = format!("__reviewed_{index}");
                    libraries.insert(package.clone());
                    invocation.push(name.clone());
                    harnesses.push(Harness {
                        name,
                        library: library.clone(),
                        source: source.clone(),
                    });
                    args
                }
                (bin, args) => {
                    bins.insert(bin.to_owned());
                    invocation.push(bin.to_owned());
                    args
                }
            };
            invocation.extend_from_slice(parameters);
            probes.push(invocation);
        }
        let mut build = Vec::new();
        for (operation, targets) in [("cargo-build-bins", bins), ("cargo-build-libs", libraries)] {
            if !targets.is_empty() {
                let mut args = vec![operation.into()];
                args.extend(targets);
                build.push(args);
            }
        }
        if build.is_empty() {
            let mut args = vec!["cargo-build-packages".into()];
            args.extend(packages);
            build.push(args);
        }
        Self {
            test: grant.commands.iter().any(|cmd| cmd == "cargo-test"),
            build,
            harnesses,
            probes,
        }
    }
}

impl Inputs {
    pub(super) fn prepare_harnesses(&self, programs: &Path) -> Result {
        for harness in &self.harnesses {
            fs::write(
                programs.join(format!("{}.rs", harness.name)),
                &harness.source,
            )?;
        }
        Ok(())
    }
}

/// Cargo treats a filter matching zero tests as success. Require exactly one
/// passing, unignored test and its full name. Keep only the stable result line.
fn exact_test<'a>(name: &str, stdout: &'a str) -> Option<&'a str> {
    let rows = stdout
        .lines()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    let ["running 1 test", line, summary] = rows.as_slice() else {
        return None;
    };
    if *line != format!("test {name} ... ok")
        || !summary.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; ")
    {
        return None;
    }
    Some(line)
}

pub(super) fn observation(args: &[String], exit: Option<i32>, stdout: &str) -> Output {
    let digest = match args {
        [op, _, _, name] if op == "cargo-test-exact" => exact_test(name, stdout).map_or_else(
            || digest(&[]),
            |line| digest(format!("{line}\n").as_bytes()),
        ),
        _ => digest(stdout.as_bytes()),
    };
    Output { exit, digest }
}

/// Compile all reviewed programs before the first case, and run any ordinary
/// repository tests last so they cannot supply or rewrite a probed executable.
pub(super) fn verify(
    inputs: &Inputs,
    target: &Path,
    programs: &Path,
    mut call: impl FnMut(&[String]) -> Result<Output>,
) -> Result<Observations> {
    let mut observed = Observations::default();
    for args in &inputs.build {
        observed.build = call(args)?;
        if observed.build.exit != Some(0) {
            return Ok(observed);
        }
    }
    for harness in &inputs.harnesses {
        let compiled = call(&[
            "compile-harness".into(),
            harness.library.clone(),
            harness.name.clone(),
        ])?;
        if compiled.exit != Some(0) {
            return Ok(observed);
        }
    }
    let invocations = inputs
        .probes
        .iter()
        .filter(|a| a[0] == "invoke")
        .cloned()
        .collect::<Vec<_>>();
    if !invocations.is_empty() && verifier_inputs::programs(target, programs, &invocations).is_err()
    {
        return Ok(observed);
    }
    for args in &inputs.probes {
        observed.probes.push(call(args)?);
    }
    if inputs.test {
        observed.test = call(&["cargo-test".into()])?;
    }
    Ok(observed)
}
