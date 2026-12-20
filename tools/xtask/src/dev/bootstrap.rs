//! Distinguish an empty Desktop cluster from an incomplete retained installation.

use super::{NAMESPACE, kube, process};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, process::Command};

pub fn installed() -> Result<bool> {
    let namespace = process::output(kube().args([
        "get",
        "namespace",
        NAMESPACE,
        "--ignore-not-found",
        "-o",
        "json",
    ]))?;
    if namespace.is_empty() {
        // Create once with the ownership label. Never patch or adopt an existing namespace.
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("namespace.json");
        let manifest = json!({"apiVersion":"v1","kind":"Namespace","metadata":{
            "name":NAMESPACE,"labels":{"orchestrator.ayni.dev/environment":"local"}
        }});
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        process::run(kube().args(["create", "-f"]).arg(path))?;
        return Ok(false);
    }
    let ns: Value = serde_json::from_str(&namespace)?;
    ensure!(
        ns["metadata"]["labels"]["orchestrator.ayni.dev/environment"] == "local"
            && ns["metadata"]["deletionTimestamp"].is_null(),
        "local namespace owner mismatch or deletion pending"
    );
    let deployment = process::output(kube().args([
        "get",
        "deployment/control-plane",
        "--ignore-not-found",
        "-o",
        "json",
    ]))?;
    let release = process::output(Command::new("helm").args([
        "--kube-context",
        "docker-desktop",
        "--namespace",
        NAMESPACE,
        "list",
        "--filter",
        "^ayni-orchestrator$",
        "--short",
    ]))?;
    let storage = process::output(kube().args(["get", "pvc", "-o", "name"]))?;
    classify(&release, &deployment, !storage.is_empty())
}

fn classify(release: &str, deployment: &str, storage: bool) -> Result<bool> {
    if release.is_empty() && deployment.is_empty() && !storage {
        return Ok(false);
    }
    ensure!(
        release == "ayni-orchestrator" && !deployment.is_empty(),
        "incomplete local installation with retained resources; restore the release before starting"
    );
    let existing: Value = serde_json::from_str(deployment)?;
    let owner = &existing["metadata"]["annotations"];
    ensure!(
        owner["meta.helm.sh/release-name"] == release
            && owner["meta.helm.sh/release-namespace"] == NAMESPACE,
        "control plane is not owned by the local release"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_empty_clusters_skip_the_migration_preflight() -> Result<()> {
        let name = "ayni-orchestrator";
        assert!(!classify("", "", false)?);
        assert!(classify("", "", true).is_err());
        assert!(classify(name, "", false).is_err());
        assert!(classify("", "{}", false).is_err());
        assert!(classify(name, "{}", true).is_err());
        let owned = json!({"metadata":{"annotations":{
            "meta.helm.sh/release-name":name,"meta.helm.sh/release-namespace":NAMESPACE}}});
        assert!(classify(name, &owned.to_string(), true)?);
        Ok(())
    }
}
