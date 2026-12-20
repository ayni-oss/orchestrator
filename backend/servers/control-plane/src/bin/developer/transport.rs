use super::{Error, Result};
use std::io::{BufRead as _, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tonic::transport::{Channel, Endpoint};

pub(super) struct Forward(Child);
impl Drop for Forward {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn local(value: &str) -> Result<SocketAddr> {
    value
        .strip_prefix("http://")
        .unwrap_or(value)
        .parse::<SocketAddr>()
        .ok()
        .filter(|a| a.ip().is_loopback() && a.port() != 0)
        .ok_or_else(|| Error::usage("Use a loopback gRPC endpoint such as http://127.0.0.1:50051."))
}

fn discover() -> Result<(SocketAddr, Forward)> {
    let mut child = Forward(
        Command::new("kubectl")
            .args([
                "--context",
                "docker-desktop",
                "--namespace",
                "ayni-orchestrator-live",
                "--request-timeout=20s",
                "port-forward",
                "--address",
                "127.0.0.1",
                "--pod-running-timeout=20s",
                "deployment/control-plane",
                ":50051",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::blocked("Install kubectl or specify --endpoint."))?,
    );
    let mut reader = BufReader::new(
        child
            .0
            .stdout
            .take()
            .ok_or_else(|| Error::invalid("Missing kubectl output."))?,
    );
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let address = line
        .trim()
        .strip_prefix("Forwarding from ")
        .and_then(|s| s.strip_suffix(" -> 50051"))
        .ok_or_else(|| {
            Error::blocked(
                "No local control plane. Check cargo xtask dev status or use --endpoint.",
            )
        })?;
    let address = local(address)?;
    std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
    Ok((address, child))
}

pub(super) async fn connect(endpoint: Option<&str>) -> Result<(Channel, Option<Forward>)> {
    let (address, forward) = if let Some(address) = endpoint {
        (local(address)?, None)
    } else {
        let (address, fwd) = discover()?;
        (address, Some(fwd))
    };
    let channel = Endpoint::from_shared(format!("http://{address}"))
        .map_err(|_| Error::invalid("Invalid local endpoint."))?
        .connect_timeout(Duration::from_secs(8))
        .connect()
        .await
        .map_err(|_| {
            Error::blocked("Cannot connect to control plane. Check endpoint and controller status.")
        })?;
    Ok((channel, forward))
}

#[cfg(test)]
mod tests {
    #[test]
    fn loopback_only() {
        for value in ["127.0.0.1:10", "http://[::1]:8080"] {
            assert!(super::local(value).is_ok());
        }
        for value in [
            "localhost:1",
            "https://127.0.0.1:3",
            "192.0.2.1:99",
            "127.0.0.1:0",
            "127.0.0.1:10/path",
        ] {
            assert!(super::local(value).is_err());
        }
    }
}
