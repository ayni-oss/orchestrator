mod bootstrap;
mod cli;
mod credentials;
mod images;
mod import;
mod inputs;
mod process;
mod reconcile;
mod rpc;
mod state;

pub use rpc::Client as RpcClient;

use anyhow::{Context as _, Result, ensure};
use state::Status;
use std::{
    env, fs,
    path::Path,
    process::Command,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

pub const NAMESPACE: &str = "ayni-orchestrator-live";
pub fn kube() -> Command {
    let mut command = Command::new("kubectl");
    command.args([
        "--context",
        "docker-desktop",
        "--namespace",
        NAMESPACE,
        "--request-timeout=20s",
    ]);
    command
}

pub fn run(args: &[String]) -> Result<()> {
    if args.first().is_some_and(|arg| arg == "import-signer") {
        return import::additional_signer(&args[1..]);
    }
    let (action_args, settings) = match args.iter().position(|v| v == "--env-file") {
        Some(i) => {
            let (path, name) = match &args[i + 1..] {
                [path] => (path, "Local development"),
                [path, flag, name] if flag == "--name" => (path, name.as_str()),
                _ => anyhow::bail!("usage: dev [import] --env-file PATH [--name NAME]"),
            };
            (&args[..i], Some((Path::new(path), name)))
        }
        None => (args, None),
    };
    if action_args == ["import"] {
        let (file, name) = settings.context("dev import requires --env-file PATH")?;
        return import::run(file, name);
    }
    run_controller(action_args, settings)
}

fn run_controller(args: &[String], settings: Option<(&Path, &str)>) -> Result<()> {
    ensure!(
        args.len() <= 1,
        "usage: cargo xtask dev [status|stop|redeploy]"
    );
    let action = args.first().map_or("start", String::as_str);
    ensure!(
        ["start", "status", "stop", "redeploy"].contains(&action),
        "unknown dev command: {action}"
    );
    ensure!(
        settings.is_none() || action == "start",
        "--env-file is only supported for startup and import"
    );
    let directory = state::directory()?;
    let lock = state::lock(&directory)?;
    if lock.try_lock().is_err() {
        let owner =
            state::read(&directory).context("controller is starting; retry status shortly")?;
        if action == "stop" || action == "redeploy" {
            if action == "redeploy" {
                ensure!(
                    owner.checkout == env::current_dir()?,
                    "{} owns development; stop it before changing checkout",
                    owner.checkout.display()
                );
            }
            fs::write(directory.join(format!("{action}.request")), &owner.session)?;
            println!("Requested {action} from controller {}", owner.pid);
            if action == "stop" {
                let deadline = Instant::now() + Duration::from_secs(45);
                while lock.try_lock().is_err() {
                    ensure!(
                        Instant::now() < deadline,
                        "controller is still stopping; inspect cargo xtask dev status"
                    );
                    thread::sleep(Duration::from_millis(100));
                }
            }
        } else {
            print_status(&owner, true)?;
            if let Some((file, name)) = settings {
                import::run(file, name)?;
            }
        }
        return Ok(());
    }
    if action == "status" {
        if let Ok(status) = state::read(&directory) {
            print_status(&status, false)?;
        } else {
            println!("Development is stopped. Start with cargo xtask dev.");
        }
        return Ok(());
    }
    if action == "stop" {
        reconcile::stop_workloads()?;
        return Ok(());
    }
    let runtime = tokio::runtime::Runtime::new()?;
    let _signals = runtime.spawn(async {
        if let Ok(mut term) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            process::STOP.store(true, Ordering::Relaxed);
        }
    });
    start(&directory, settings)
}
fn print_status(status: &Status, running: bool) -> Result<()> {
    let mut value = serde_json::to_value(status)?;
    value["controller_running"] = running.into();
    value["cli"] = serde_json::to_value(status.checkout.join(cli::PATH))?;
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
fn preflight() -> Result<bool> {
    for name in ["AYNI_ORCHESTRATOR_CONTEXT", "AYNI_ORCHESTRATOR_NAMESPACE"] {
        ensure!(
            env::var_os(name).is_none(),
            "remove {name}. Development uses a fixed context and namespace"
        );
    }
    ensure!(
        process::output(Command::new("kubectl").args([
            "config",
            "get-contexts",
            "docker-desktop",
            "-o",
            "name"
        ]))? == "docker-desktop",
        "Docker Desktop Kubernetes context unavailable"
    );
    images::validate_node()?;
    ensure!(
        process::output(Command::new("helm").args(["version", "--template", "{{ .Version }}"]))?
            .starts_with("v4.1.1"),
        "Helm 4.1.1 required"
    );
    let installed = bootstrap::installed()?;
    credentials::ensure_local()?;
    Ok(installed)
}

fn current_branch() -> Result<String> {
    // Finish this short read like the file scan. The build cancellation path
    // would otherwise turn a stop during status refresh into an error.
    let branch = crate::command::output("git", &["branch", "--show-current"])?;
    Ok(branch.trim_end().to_owned())
}

fn start(directory: &Path, settings: Option<(&Path, &str)>) -> Result<()> {
    let installed = preflight()?;
    let previous = state::read(directory).unwrap_or_default();
    let checkout = env::current_dir()?;
    let mut status = Status {
        pid: std::process::id(),
        session: uuid::Uuid::new_v4().to_string(),
        checkout: checkout.clone(),
        branch: current_branch()?,
        ..Status::default()
    };
    if installed && previous.checkout == checkout {
        status.active = previous.active;
        status.images = previous.images;
        // A manual Cargo build may have replaced the binary since the last session.
        if cli::available()
            && let Ok(digest) = cli::digest(Path::new(cli::PATH))
            && previous.cli_digest.as_ref() == Some(&digest)
        {
            status.cli_digest = Some(digest);
        } else {
            status.active.remove("cli");
        }
    }
    status.phase(
        directory,
        "starting",
        "Preparing the singleton development session",
    )?;
    let initial = inputs::snapshot()?;
    if !status.active.is_empty() {
        reconcile::resume_workloads()?;
    }
    // The main loop may be blocked in a long build. Let the same cancellation
    // path handle a stop command from another terminal and a process signal.
    let outcome = thread::scope(|scope| {
        let session = status.session.clone();
        scope.spawn(move || {
            while !process::STOP.load(Ordering::Relaxed) {
                if requested(directory, "stop", &session) {
                    process::STOP.store(true, Ordering::Relaxed);
                    break;
                }
                thread::sleep(Duration::from_millis(200));
            }
        });
        let result = watch(directory, &mut status, &initial, settings);
        process::STOP.store(true, Ordering::Relaxed);
        result
    });
    // Shutdown must remain possible after cancellation has interrupted a build.
    let shutdown = reconcile::stop_workloads();
    status.phase(
        directory,
        "stopped",
        "Application controllers stopped. Storage retained.",
    )?;
    outcome.and(shutdown)
}
fn requested(directory: &Path, action: &str, session: &str) -> bool {
    let path = directory.join(format!("{action}.request"));
    let valid = fs::read_to_string(&path).is_ok_and(|value| value == session);
    if valid {
        let _ = fs::remove_file(path);
    }
    valid
}
fn watch(
    directory: &Path,
    status: &mut Status,
    initial: &std::collections::BTreeMap<String, String>,
    mut settings: Option<(&Path, &str)>,
) -> Result<()> {
    let mut attempted = None;
    let mut desired = initial.clone();
    let mut changed = Instant::now();
    loop {
        if process::STOP.load(Ordering::Relaxed) {
            return Ok(());
        }
        let current = inputs::snapshot()?;
        if current.get("controller") == initial.get("controller") {
            if current != desired {
                desired = current;
                changed = Instant::now();
            }
            let forced = requested(directory, "redeploy", &status.session);
            if forced
                || (status.phase == "ready" && !cli::available())
                || (attempted.as_ref() != Some(&desired)
                    && changed.elapsed() >= Duration::from_secs(1))
            {
                attempted = Some(desired.clone());
                if let Err(error) = reconcile::apply(directory, status, &desired, forced) {
                    if process::STOP.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    status.phase(
                        directory,
                        "failed",
                        format!(
                            "{error:#}. Fix the source or run cargo xtask dev redeploy to retry."
                        ),
                    )?;
                } else if let Some((file, name)) = settings.take()
                    && let Err(error) = import::run(file, name)
                {
                    eprintln!(
                        "Credential import incomplete: {error:#}. Retry the import with the same file and connection name."
                    );
                }
            }
        } else {
            status.phase(
                directory,
                "restart_required",
                "Development controller changed; run cargo xtask dev stop, then cargo xtask dev",
            )?;
        }
        status.branch = current_branch()?;
        status.save(directory)?;
        thread::sleep(Duration::from_millis(500));
    }
}
