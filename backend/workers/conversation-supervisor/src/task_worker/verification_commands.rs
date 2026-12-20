//! No shell parsing or project-selected executable paths. The caller has
//! already dropped identity and installed network and filesystem isolation.
use super::Result;
use std::{fs, path::Path, process::Command};

#[derive(Clone, Copy)]
pub(super) enum Tools {
    Certified,
    #[cfg(test)]
    Fixture,
}

impl Tools {
    fn compiler(self, program: &str) -> Command {
        let mut command = match self {
            Self::Certified => {
                let mut entrypoint = Command::new("/usr/local/bin/ayni-entrypoint");
                entrypoint.arg(program);
                entrypoint
            }
            #[cfg(test)]
            Self::Fixture => Command::new(if program == "cargo" {
                env!("CARGO")
            } else {
                program
            }),
        };
        command
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .env("CARGO_PROFILE_TEST_DEBUG", "0")
            .env("CARGO_BUILD_JOBS", "2")
            .env("CARGO_NET_OFFLINE", "true");
        command
    }

    fn cargo(self, operation: &str, target: &Path) -> Command {
        let mut command = self.compiler("cargo");
        command
            .args([
                operation,
                "--locked",
                "--offline",
                "--quiet",
                "--target-dir",
            ])
            .arg(target);
        command
    }
}

fn name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn test_exact(
    tools: Tools,
    target: &Path,
    package: &str,
    selection: &str,
    test: &str,
) -> Result<Command> {
    if !name(package) || !test.split("::").all(name) {
        return Err("invalid Rust test selection".into());
    }
    let mut command = tools.cargo("test", target);
    command.args(["--package", package]);
    match selection.split_once(':') {
        Some(("bin", bin)) if name(bin) => {
            command.args(["--bin", bin]);
        }
        Some(("test", suite)) if name(suite) => {
            command.args(["--test", suite]);
        }
        None if selection == "lib" => {
            command.arg("--lib");
        }
        _ => return Err("invalid Rust test target".into()),
    }
    command.args([
        "--",
        "--exact",
        test,
        "--color",
        "never",
        "--format",
        "pretty",
        "--test-threads=1",
    ]);
    Ok(command)
}

fn compile_harness(
    tools: Tools,
    target: &Path,
    programs: &Path,
    library: &str,
    bin: &str,
) -> Result<Command> {
    if !name(library) || !name(bin) || !bin.starts_with("__reviewed_") {
        return Err("invalid external Rust harness".into());
    }
    let debug = target.join("debug");
    let rlib = debug.join(format!("lib{library}.rlib"));
    let mut command = tools.compiler("rustc");
    command
        .args(["--edition=2024", "--crate-type=bin", "-L"])
        .arg(format!("dependency={}", debug.join("deps").display()))
        .arg("--extern")
        .arg(format!("{library}={}", rlib.display()))
        .arg(programs.join(format!("{bin}.rs")))
        .arg("-o")
        .arg(debug.join(bin));
    Ok(command)
}

pub(super) fn command(
    args: &[String],
    target: &Path,
    programs: &Path,
    tools: Tools,
) -> Result<Command> {
    match args {
        [op] if op == "cargo-test" => Ok(tools.cargo("test", target)),
        [op, package, selection, test] if op == "cargo-test-exact" => {
            test_exact(tools, target, package, selection, test)
        }
        [op, library, bin] if op == "compile-harness" => {
            compile_harness(tools, target, programs, library, bin)
        }
        [op, bin, parameters @ ..] if op == "invoke" && name(bin) => {
            let path = programs.join(bin);
            if !fs::symlink_metadata(programs)?.is_dir() || !fs::symlink_metadata(&path)?.is_file()
            {
                return Err("expected a regular Rust binary".into());
            }
            let mut command = Command::new(path);
            command.args(parameters);
            Ok(command)
        }
        [op, items @ ..] if !items.is_empty() && items.iter().all(|item| name(item)) => {
            let mut command = tools.cargo("build", target);
            let flag = match op.as_str() {
                "cargo-build-bins" => "--bin",
                "cargo-build-libs" => {
                    command.arg("--lib");
                    "--package"
                }
                "cargo-build-packages" => "--package",
                _ => return Err("unsupported Cargo selector".into()),
            };
            for item in items {
                command.args([flag, item]);
            }
            Ok(command)
        }
        _ => Err("unsupported verification command".into()),
    }
}
