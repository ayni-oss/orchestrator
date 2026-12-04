use super::super::{kube, process::Owned};
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    process::{Command, Stdio},
};

pub struct Client {
    _forward: Owned,
    endpoint: String,
}

#[derive(Debug)]
pub struct RpcFailure(pub Option<i32>);
impl std::fmt::Display for RpcFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RPC failed (grpcurl exit {:?})", self.0)
    }
}
impl std::error::Error for RpcFailure {}

impl Client {
    pub fn connect() -> Result<Self> {
        let mut forward = Owned::spawn(
            kube()
                .args([
                    "port-forward",
                    "--address",
                    "127.0.0.1",
                    "--pod-running-timeout=20s",
                    "deployment/control-plane",
                    ":50051",
                ])
                .stdout(Stdio::piped()),
        )?;
        let mut line = String::new();
        // Keep the output reader alive until kubectl exits: it reports each connection.
        let mut reader = BufReader::new(
            forward
                .0
                .stdout
                .take()
                .context("missing forwarding output")?,
        );
        reader.read_line(&mut line)?;
        let port = line
            .trim()
            .strip_prefix("Forwarding from 127.0.0.1:")
            .and_then(|v| v.strip_suffix(" -> 50051"))
            .and_then(|v| v.parse::<u16>().ok())
            .context("Docker Desktop control-plane port forward did not start")?;
        std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
        Ok(Self {
            _forward: forward,
            endpoint: format!("127.0.0.1:{port}"),
        })
    }

    pub fn call(&self, method: &str, body: &Value) -> Result<Value> {
        let mut child = Command::new("grpcurl")
            .args([
                "-plaintext",
                "-max-time",
                "40",
                "-d",
                "@",
                &self.endpoint,
                &format!("ayni.orchestrator.v1.{method}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("start grpcurl (required for env import)")?;
        let mut input = child.stdin.take().context("missing RPC input")?;
        let written = serde_json::to_writer(&mut input, body);
        let flushed = input.flush();
        drop(input);
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(RpcFailure(output.status.code()).into());
        }
        written?;
        flushed?;
        serde_json::from_slice(&output.stdout).context("invalid configuration response")
    }

    pub fn list(&self, method: &str, field: &str) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let mut after = String::new();
        loop {
            let page = self.call(method, &json!({"afterId":after,"limit":100}))?;
            if let Some(batch) = page[field].as_array() {
                items.extend(batch.iter().cloned());
            }
            let Some(next) = page["nextAfterId"].as_str().filter(|v| !v.is_empty()) else {
                return Ok(items);
            };
            ensure!(next > after.as_str(), "invalid configuration page cursor");
            next.clone_into(&mut after);
        }
    }
}
