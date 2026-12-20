use super::{Args, Cli, Error, Result, Value, json};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
struct Pending {
    method: String,
    args: Args,
    request: Value,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub workspace: String,
    pub project: String,
    pub repository: String,
    pub conversation: String,
    pub plan: String,
    pub task: String,
    pub attempt: String,
    pub cursor: String,
    #[serde(default)]
    pub receipts: std::collections::BTreeMap<String, String>,
    revision: u64,
    pub(super) endpoint: String,
    pending: Option<Pending>,
}

pub(super) fn path(args: &Args) -> Result<PathBuf> {
    if let Some(path) = args.get("state") {
        return Ok(path.into());
    }
    let root = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .ok_or_else(|| Error::usage("Set --state PATH or HOME."))?;
    Ok(root.join("ayni-orchestrator/cli/session.json"))
}

impl State {
    pub fn select_conversation(&mut self, id: String) {
        if self.conversation != id {
            self.conversation = id;
            self.cursor.clear();
            self.plan.clear();
            self.task.clear();
            self.attempt.clear();
        }
    }

    pub fn select_plan(&mut self, id: String) {
        if self.plan != id {
            self.plan = id;
            self.task.clear();
            self.attempt.clear();
        }
    }

    pub fn select_task(&mut self, id: String) {
        if self.task != id {
            self.task = id;
            self.attempt.clear();
        }
    }

    pub fn select_project(&mut self, workspace: &str, project: &str) {
        if self.workspace != workspace || self.project != project {
            self.workspace = workspace.into();
            self.project = project.into();
            self.repository.clear();
            self.receipts.clear();
            self.conversation.clear();
            self.cursor.clear();
            self.plan.clear();
            self.task.clear();
            self.attempt.clear();
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(raw) => Ok(serde_json::from_slice(&raw)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.into()),
        }
    }

    pub fn summary(&self) -> Value {
        json!({"workspace":self.workspace,"project":self.project,"repository":self.repository,
           "conversation":self.conversation,"plan":self.plan,"task":self.task,"attempt":self.attempt,
           "lastReceipts":self.receipts,"pending":self.pending.as_ref().map(|p| &p.method)})
    }

    pub fn prepare(&mut self, args: &mut Args) -> Result<()> {
        if args.cmd == "resume" {
            let prior = self
                .pending
                .as_ref()
                .ok_or_else(|| Error::usage("No pending command to resume."))?;
            if args.get("endpoint").is_some_and(|e| e != self.endpoint) {
                return Err(Error::conflict("Cannot redirect a pending command."));
            }
            args.restore(&prior.args);
            return Ok(());
        }
        let endpoint = args.get("endpoint").unwrap_or_default();
        if self.revision > 0 && self.endpoint != endpoint {
            return Err(Error::conflict(
                "This session belongs to another endpoint. Use its original endpoint or a separate --state file.",
            ));
        }
        if self.pending.is_some() {
            return Err(Error::conflict(
                "Unconfirmed command. Use pending or resume before another command.",
            ));
        }
        endpoint.clone_into(&mut self.endpoint);
        let workspace = args.get("workspace").unwrap_or(&self.workspace).to_owned();
        let project = args
            .get("project")
            .unwrap_or(if workspace == self.workspace {
                &self.project
            } else {
                ""
            })
            .to_owned();
        self.select_project(&workspace, &project);
        if let Some(id) = args.get("conversation") {
            self.select_conversation(id.into());
        }
        if let Some(id) = args.get("plan") {
            self.select_plan(id.into());
        }
        if let Some(id) = args.get("task") {
            self.select_task(id.into());
        }
        if let Some(id) = args.get("attempt") {
            id.clone_into(&mut self.attempt);
        }
        Ok(())
    }

    fn store(&mut self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_name)?;
        lock.try_lock().map_err(|_| {
            Error::conflict("Session is busy. Retry after the other command finishes.")
        })?;
        if Self::load(path)?.revision != self.revision {
            return Err(Error::conflict(
                "Session changed in another process. Refresh status.",
            ));
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Error::invalid("Session revision exhausted."))?;
        let mut out = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut out, &self)?;
        out.flush()?;
        out.as_file().sync_all()?;
        out.persist(path).map_err(|err| err.error)?;
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        Ok(())
    }
}

impl Cli {
    pub fn save(&mut self) -> Result<()> {
        self.state.store(&self.path)
    }
    pub fn pending<T: DeserializeOwned>(&self, method: &str) -> Result<Option<T>> {
        self.state
            .pending
            .as_ref()
            .filter(|p| p.method == method)
            .map(|p| serde_json::from_value(p.request.clone()).map_err(Error::from))
            .transpose()
    }

    pub fn begin<T: Serialize>(&mut self, method: &str, req: &T) -> Result<()> {
        let request = serde_json::to_value(req)?;
        if let Some(prior) = &self.state.pending {
            if prior.method != method || prior.request != request {
                return Err(Error::conflict(
                    "The pending request differs. Resume the original operation.",
                ));
            }
        } else {
            self.state.pending = Some(Pending {
                method: method.into(),
                args: self.args.clone(),
                request,
            });
        }
        self.save()
    }

    pub fn finish(&mut self, method: &str) -> Result<()> {
        if self
            .state
            .pending
            .as_ref()
            .is_none_or(|p| p.method != method)
        {
            return Err(Error::conflict("Operation and receipt do not match."));
        }
        self.state.pending = None;
        self.save()
    }

    pub fn reject(&mut self) -> Result<()> {
        if self.state.pending.take().is_some() {
            self.save()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_save_cannot_erase_pending_write() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("session.json");
        let mut first = State::load(&path)?;
        let mut stale = State::load(&path)?;
        let args = Args::parse(["run", "--approve", "abcdef"].map(String::from))?;
        first.pending = Some(Pending {
            method: "start".into(),
            args: args.clone(),
            request: json!({"idempotencyKey":"same"}),
        });
        first.store(&path)?;
        assert!(stale.store(&path).is_err());
        let mut restored = State::load(&path)?;
        let mut resume = Args::parse(["resume".to_owned()])?;
        restored.prepare(&mut resume)?;
        assert_eq!(resume, args);
        assert!(restored.prepare(&mut resume).is_err());
        assert_eq!(
            restored.pending.as_ref().map(|p| &p.request),
            Some(&json!({"idempotencyKey":"same"}))
        );
        Ok(())
    }

    #[test]
    fn project_change_clears_nested_selections() {
        let mut state = State {
            project: "one".into(),
            attempt: "old".into(),
            plan: "draft".into(),
            ..State::default()
        };
        state.select_project("workspace", "two");
        assert!(state.attempt.is_empty() && state.plan.is_empty());
    }
}
