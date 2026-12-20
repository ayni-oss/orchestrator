//! Register an existing signing identity under a second, explicitly reviewed key ID.
use super::{Client, settings, signer};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::fs;

pub fn additional_signer(args: &[String]) -> Result<()> {
    let [file_flag, file, key_flag, id, public_flag, expected] = args else {
        anyhow::bail!("usage: dev import-signer --env-file PATH --key-id ID --public-key HEX");
    };
    ensure!(
        file_flag == "--env-file" && key_flag == "--key-id" && public_flag == "--public-key",
        "expected --env-file, --key-id and --public-key in order"
    );
    let (source, seed, public) = settings::parse(
        &fs::read_to_string(file).context("cannot read credentials file")?,
        "Local development",
    )?
    .signer
    .context("no runtime signer in credentials file")?;
    ensure!(
        public == *expected,
        "signer differs from reviewed public key"
    );
    let client = Client::connect()?;
    let records = client.list("RuntimePreparationService/ListRuntimeSigners", "signers")?;
    check_binding(&records, &source, id, &public)?;
    let receipt = signer(&client, id, &seed, &public)?;
    println!("Runtime signer {id}: {public} (signer {receipt})");
    Ok(())
}

fn check_binding(records: &[Value], source: &str, id: &str, public: &str) -> Result<()> {
    ensure!(
        id != source
            && (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "expected a different, valid signing key ID"
    );
    ensure!(
        records
            .iter()
            .any(|v| v["keyId"] == source && v["publicKey"] == public && v["enabled"] == true),
        "import and review the original signer first"
    );
    ensure!(
        records
            .iter()
            .all(|v| v["keyId"] != id || (v["publicKey"] == public && v["enabled"] == true)),
        "requested ID has a disabled or different signer"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn additional_id_preserves_existing_bindings() -> Result<()> {
        let record = json!({"keyId":"first","publicKey":"one","enabled":true});
        let mut records = vec![record];
        check_binding(&records, "first", "new", "one")?;
        for id in ["first", "", "invalid/name"] {
            assert!(check_binding(&records, "first", id, "one").is_err());
        }
        assert!(check_binding(&records, "first", "new", "two").is_err());
        records.push(json!({"keyId":"new","publicKey":"two","enabled":true}));
        assert!(check_binding(&records, "first", "new", "one").is_err());
        records[1]["publicKey"] = json!("one");
        check_binding(&records, "first", "new", "one")?;
        for i in [0, 1] {
            records[i]["enabled"] = json!(false);
            assert!(check_binding(&records, "first", "new", "one").is_err());
            records[i]["enabled"] = json!(true);
        }
        Ok(())
    }
}
