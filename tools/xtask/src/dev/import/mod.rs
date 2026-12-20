//! Explicit install-time configuration of the retained Docker Desktop environment.
mod additional;
mod settings;
mod transport;

pub use additional::additional_signer;

use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{fs, path::Path};
use transport::{Client, RpcFailure};

pub fn run(file: &Path, name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name == name.trim() && name.len() <= 120,
        "invalid connection name"
    );
    let settings = settings::parse(
        &fs::read_to_string(file).context("cannot read credentials file")?,
        name,
    )?;
    let client = Client::connect()?;
    let mut failures = Vec::new();
    for input in settings.connections {
        let capability = input["capability"]
            .as_str()
            .unwrap_or("source_control")
            .to_owned();
        let result = connection(&client, &input, &capability).and_then(|record| {
            if capability == "source_control" {
                verify_installation(
                    &client,
                    &record,
                    settings
                        .installation
                        .as_deref()
                        .context("missing installation ID")?,
                )?;
            }
            Ok(())
        });
        match result {
            Ok(()) => println!("{capability}: validated"),
            Err(error) => failures.push(format!("{capability}: {error:#}")),
        }
    }
    if let Some((id, seed, public)) = settings.signer {
        match signer(&client, &id, &seed, &public) {
            Ok(signer_id) => println!("Runtime signer {id}: {public} (signer {signer_id})"),
            Err(error) => failures.push(format!("runtime signer: {error:#}")),
        }
    }
    ensure!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn signer(client: &Client, id: &str, seed: &str, public: &str) -> Result<String> {
    let signers = client.list("RuntimePreparationService/ListRuntimeSigners", "signers")?;
    if let Some(record) = signers
        .iter()
        .find(|v| v["keyId"] == id && v["publicKey"] == public && v["enabled"] == true)
    {
        return Ok(record["id"]
            .as_str()
            .context("missing signer ID")?
            .to_owned());
    }
    ensure!(
        !signers
            .iter()
            .any(|v| v["keyId"] == id && v["publicKey"] == public),
        "matching signing key is disabled; review Runtime signing"
    );
    let display = if signers.iter().any(|v| v["keyId"] == id) {
        format!("Imported signer ({})", &public[..12])
    } else {
        id.to_owned()
    };
    let op = client.call(
        "RuntimePreparationService/ProvisionRuntimeSigner",
        &json!({
            "idempotencyKey": format!("install-signer-{:x}",Sha256::digest(json!([id,public]).to_string())),
            "keyId":id,"displayName":display,"mode":"import","signingSeed":seed
        }),
    )?;
    ensure!(
        op["operation"]["state"] == "completed"
            && op["signer"]["keyId"] == id
            && op["signer"]["publicKey"] == public
            && op["signer"]["enabled"] == true,
        "signer import incomplete; check Runtime signing and retry"
    );
    Ok(op["signer"]["id"]
        .as_str()
        .context("missing signer ID")?
        .to_owned())
}

fn verify_installation(client: &Client, record: &Value, id: &str) -> Result<()> {
    let mut page = 1;
    loop {
        let result = client.call(
            "RepositoryService/ListGithubInstallations",
            &json!({
                "connectionId": record["id"],
                "expectedConnectionRevision": record["revision"],
                "page": page
            }),
        )?;
        ensure!(
            result["safeReason"].as_str().unwrap_or_default().is_empty(),
            "GitHub installation discovery failed"
        );
        if let Some(item) = result["installations"]
            .as_array()
            .and_then(|v| v.iter().find(|i| i["installationId"] == id))
        {
            ensure!(
                item["suspended"] != true,
                "GitHub App installation is suspended"
            );
            return Ok(());
        }
        let next = result["nextPage"].as_u64().unwrap_or(0);
        ensure!(next > page, "configured GitHub installation is unavailable");
        page = next;
    }
}

fn save_request(input: &Value, id: &str, revision: u64, capability: &str) -> Value {
    // All identity inputs are public. The server compares private material on an exact replay.
    let identity = json!([input["displayName"], capability, id, revision]);
    let mut body = input.clone();
    body["idempotencyKey"] = json!(format!(
        "install-{:x}",
        Sha256::digest(identity.to_string())
    ));
    if revision != 0 {
        body["connectionId"] = json!(id);
        body["expectedRevision"] = json!(revision.to_string());
    }
    body
}

fn connection(client: &Client, input: &Value, capability: &str) -> Result<Value> {
    let github = capability == "source_control";
    let save = if github {
        "ConnectionService/SaveGithubConnection"
    } else {
        "ConnectionService/SaveProviderConnection"
    };
    let validate = if github {
        "ConnectionService/ValidateGithubConnection"
    } else {
        "ConnectionService/ValidateProviderConnection"
    };
    let records = client.list("ConnectionService/ListConnections", "connections")?;
    let mut named = records
        .iter()
        .filter(|v| v["displayName"] == input["displayName"] && v["capability"] == capability);
    let current = named.next();
    ensure!(named.next().is_none(), "ambiguous connection name");
    let mut id = "";
    let mut revision = 0;
    if let Some(record) = current {
        ensure!(record["enabled"] == true, "connection is disabled");
        id = record["id"].as_str().context("missing connection ID")?;
        revision = record["revision"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .context("invalid connection revision")?;
        let prior = revision - 1;
        let previous = save_request(input, if prior == 0 { "" } else { id }, prior, capability);
        // Probe the receipt first. A save against a missing creation receipt could create a duplicate.
        match client.call(
            "ConnectionService/GetConnectionOperation",
            &json!({"idempotencyKey":previous["idempotencyKey"]}),
        ) {
            Ok(receipt) if receipt["operation"]["connectionId"] == id => {
                match client.call(save, &previous) {
                    Ok(saved) if saved["operation"]["state"] != "failed" => {
                        let outcome = finish(client, validate, &saved)?;
                        let checked = client.call(
                            "ConnectionService/CheckConnection",
                            &json!({"connectionId":id,"expectedRevision":record["revision"]}),
                        )?;
                        ensure!(
                            checked["safeReason"]
                                .as_str()
                                .unwrap_or_default()
                                .is_empty(),
                            "saved connection failed revalidation"
                        );
                        return Ok(outcome);
                    }
                    Ok(_) => {}
                    Err(error) if rpc_code(&error, 6) => {} // Changed material, start a new candidate.
                    Err(error) => return Err(error),
                }
            }
            Ok(_) => {}
            Err(error) if rpc_code(&error, 5) => {}
            Err(error) => return Err(error),
        }
        ensure!(
            record["candidateCredentialRevision"]
                .as_str()
                .unwrap_or_default()
                .is_empty(),
            "another credential validation is pending; recover it first"
        );
    }
    let saved = client.call(save, &save_request(input, id, revision, capability))?;
    finish(client, validate, &saved)
}

fn rpc_code(error: &anyhow::Error, code: i32) -> bool {
    error
        .downcast_ref::<RpcFailure>()
        .is_some_and(|failure| failure.0 == Some(64 + code))
}

fn finish(client: &Client, method: &str, saved: &Value) -> Result<Value> {
    let validated = client.call(method, &json!({"operationId":saved["operation"]["id"]}))?;
    let op = &validated["operation"];
    if op["state"] != "completed" {
        bail!(
            "validation incomplete ({})",
            op["safeReason"]
                .as_str()
                .unwrap_or("check connection history")
        );
    }
    let saved = &op["connection"];
    let result = client.call(
        "ConnectionService/GetConnection",
        &json!({"connectionId":saved["id"]}),
    )?;
    let current = &result["connection"];
    ensure!(
        current["enabled"] == true
            && current["status"] == "ready"
            && current["revision"] == saved["revision"]
            && current["activeCredentialRevision"] == saved["activeCredentialRevision"],
        "connection changed since validation; review its settings and retry"
    );
    Ok(current.clone())
}
