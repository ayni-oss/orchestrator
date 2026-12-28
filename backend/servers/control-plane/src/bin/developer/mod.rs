mod args;
mod error;
mod observe;
mod project;
mod render;
mod repo;
mod state;
mod transport;
mod validation;
mod work;

use args::Args;
use ayni_orchestrator_api::v1::{
    self, project_conversation_service_client::ProjectConversationServiceClient,
};
use error::Error;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use state::State;
use std::io::{self, IsTerminal as _, Write as _};
use std::path::PathBuf;
use tonic::transport::Channel;

type Result<T> = std::result::Result<T, Error>;
struct Cli {
    args: Args,
    state: State,
    path: PathBuf,
    channel: Channel,
}

impl Cli {
    fn key() -> String {
        uuid::Uuid::now_v7().to_string()
    }
    fn workflow(&self) -> ProjectConversationServiceClient<Channel> {
        ProjectConversationServiceClient::new(self.channel.clone())
    }
    fn emit(&self, v: &Value) -> Result<()> {
        write_value(v, self.args.flag("json"))
    }
    fn preview(&self, action: &str, review: &impl Serialize) -> Result<Value> {
        let digest = review_digest(action, &self.state, review)?;
        Ok(
            json!({"action":action,"review":review,"approvalRequired":true,
            "approvalDigest":digest,"next":"Review the exact inputs, then repeat the command with --approve and this digest."}),
        )
    }
    fn approve(&self, action: &str, review: &impl Serialize) -> Result<bool> {
        if let Some(supplied) = self.args.get("approve") {
            if supplied != review_digest(action, &self.state, review)? {
                return Err(Error::conflict(
                    "Review changed. Repeat without --approve to inspect the new inputs.",
                ));
            }
            return Ok(true);
        }
        if self.args.flag("json")
            || !io::stdin().is_terminal()
            || !io::stderr().is_terminal()
            || !io::stdout().is_terminal()
        {
            return Ok(false);
        }
        render::review(&mut io::stderr(), &serde_json::to_value(review)?)?;
        eprintln!();
        eprint!("Approve {action} with these inputs? Type yes to confirm > ");
        io::stderr().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        Ok(answer.trim() == "yes")
    }

    async fn dispatch(&mut self) -> Result<Value> {
        match self.args.cmd.as_str() {
            command if command.starts_with("project ") => project::execute(self).await,
            command if command.starts_with("repo ") => repo::execute(self).await,
            "request" | "continue" | "plan review" | "plan checks" | "plan approve" | "run" => {
                work::execute(self).await
            }
            _ => observe::execute(self).await,
        }
    }
}

fn review_digest(action: &str, s: &State, review: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(&(action, &s.workspace, &s.project, &s.endpoint, review))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn write_value(v: &Value, machine: bool) -> Result<()> {
    let mut out = io::stdout().lock();
    if machine {
        serde_json::to_writer(&mut out, v)?;
    } else if !render::display(&mut out, v)? {
        serde_json::to_writer_pretty(&mut out, v)?;
    }
    writeln!(out)?;
    Ok(())
}

async fn run(words: Vec<String>) -> Result<()> {
    let mut args = Args::parse(words)?;
    let json = args.flag("json");
    if args.cmd == "help" {
        if json {
            return write_value(&json!({"help":HELP}), true);
        }
        println!("{HELP}");
        return Ok(());
    }
    let path = state::path(&args)?;
    let mut state = State::load(&path)?;
    if args.cmd == "pending" {
        return write_value(&state.summary(), json);
    }
    state.prepare(&mut args)?;
    let (channel, _forward) = transport::connect(args.get("endpoint")).await?;
    let mut cli = Cli {
        args,
        state,
        path,
        channel,
    };
    let result = cli.dispatch().await;
    if result.as_ref().is_err_and(|e| e.definitive) {
        cli.reject()?;
    }
    write_value(&result?, json)
}

pub async fn entry() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let machine = args
        .iter()
        .take_while(|word| *word != "--")
        .any(|word| word == "--json");
    match run(args).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            if machine {
                let _ = write_value(&err.detail(), true);
            } else {
                eprintln!(
                    "{}\n{}",
                    err.message,
                    err.detail()["error"]["recovery"]
                        .as_str()
                        .unwrap_or_default()
                );
            }
            std::process::ExitCode::from(err.code)
        }
    }
}

const HELP: &str = r"orchestrator    Review repository work on a local Orchestrator deployment

  project list | project use [NAME|ID]
  project create NAME [--workspace ID] [--goal TEXT]
  project model [MODEL] [--connection ID] [--input-tokens N --output-tokens N --total-tokens N]
  repo connect OWNER/REPOSITORY [--connection ID]
  repo status [REPO] | repo allow REPO | repo attach REPO
  repo inspect REPO [--base BRANCH]
  repo upgrade REPO --base BRANCH [--approve DIGEST]
  repo review-builder ayni --base main [--approve DIGEST]
  repo prepare REPO [--base BRANCH] [--registry ID] [--signer ID] [--build] [--seconds N]
  request --repo REPO [--base BRANCH] [--file PATH] [--criterion TEXT] OBJECTIVE
  continue [--file PATH] OBJECTIVE
  plan review | plan approve | run
  plan checks [--output NEW_FILE | --grant EDITED_FILE]
  steps [--after SEQUENCE] [--limit N]
  decide --candidate DIGEST --criterion ID --verdict approve|reject --reason TEXT
  status [--page-token TOKEN] | watch [--timeout SECONDS]
  diff | quality | evidence [--output NEW_FILE]
  recovery list | recovery answer --question ID --answer TEXT
  recovery propose --feedback ID --reason TEXT --action ACTION --seconds N --tokens N
  recovery confirm --proposal ID [--acknowledge-uncertainty]
  publish | cancel [--publication]
  pending | resume

Use project model without a name to list validated OpenAI connections and their models.
Use --file and --criterion repeatedly for scoped drafts, --seconds and --tokens for limits.
Without files, request and continue preview paid planning with bounded repository reads.
Use plan checks to review or replace proposed checks before approval. Execution is separate.
Use repo upgrade after inspection to review a draft PR changing only .ayni.lock.
Use repo review-builder to review a draft PR adding Ayni's manual builder signing workflow.
Review first. Repeat with --approve DIGEST to authorize that exact preview.
Use --json for noninteractive JSON, one record per line during watch.
Select --workspace, --project, --conversation, --plan, --task and --attempt by ID.
Use --state PATH for a separate session or --endpoint http://127.0.0.1:PORT for local gRPC.";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_binds_scope_effect_and_inputs() -> Result<()> {
        let mut s = State::default();
        let data = json!({"version":"v1"});
        let token = review_digest("run", &s, &data)?;
        assert_ne!(token, review_digest("publish", &s, &data)?);
        assert_ne!(token, review_digest("run", &s, &json!({"version":"v2"}))?);
        s.project = "other".into();
        assert_ne!(token, review_digest("run", &s, &data)?);
        Ok(())
    }
}
