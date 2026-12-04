use anyhow::{Context as _, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write as _};

const GITHUB: &[&str] = &[
    "GITHUB_APP_ID",
    "GITHUB_APP_INSTALLATION_ID",
    "GITHUB_APP_PRIVATE_KEY_B64",
];
const REGISTRY: &[&str] = &[
    "GHCR_IMAGE_NAMESPACE",
    "GHCR_PULL_USERNAME",
    "GHCR_PULL_TOKEN",
    "GHCR_PUSH_TOKEN",
];
const SIGNER: &[&str] = &[
    "AYNI_ENV_CERTIFICATE_KEY_ID",
    "AYNI_ENV_CERTIFICATE_SIGNING_KEY",
];

pub struct Settings {
    pub connections: Vec<Value>,
    pub installation: Option<String>,
    pub signer: Option<(String, String, String)>,
}

// Parse literal assignments without exporting the file or evaluating shell syntax.
fn assignments(text: &str) -> Result<BTreeMap<&str, &str>> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((key, raw)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if ![
            GITHUB,
            REGISTRY,
            SIGNER,
            &["OPENAI_API_KEY", "GHCR_PUSH_USERNAME"],
        ]
        .iter()
        .any(|keys| keys.contains(&key))
        {
            continue;
        }
        let raw = raw.trim();
        let value = if let Some(quote @ ('\'' | '"')) = raw.chars().next() {
            let (literal, rest) = raw[1..]
                .split_once(quote)
                .with_context(|| format!("unclosed quote in {key}"))?;
            ensure!(
                rest.trim().is_empty() || rest.trim_start().starts_with('#'),
                "unexpected text after {key}"
            );
            literal
        } else {
            raw.split_once(" #")
                .map_or(raw, |(value, _)| value.trim_end())
        };
        ensure!(
            !value.is_empty() && fields.insert(key, value).is_none(),
            "{key} is empty or duplicated"
        );
    }
    Ok(fields)
}

pub fn parse(text: &str, name: &str) -> Result<Settings> {
    let fields = assignments(text)?;
    let group = |keys: &[&str]| -> Result<bool> {
        let present = keys.iter().any(|key| fields.contains_key(key));
        if present {
            for key in keys {
                ensure!(fields.contains_key(key), "missing {key}");
            }
        }
        Ok(present)
    };
    let mut settings = Settings {
        connections: vec![],
        installation: None,
        signer: None,
    };
    if group(GITHUB)? {
        let id = fields["GITHUB_APP_ID"];
        let installation = fields["GITHUB_APP_INSTALLATION_ID"];
        ensure!(
            [id, installation]
                .iter()
                .all(|v| v.parse::<u64>().is_ok_and(|id| id > 0)),
            "invalid GitHub App or installation ID"
        );
        let pem = String::from_utf8(
            STANDARD
                .decode(fields["GITHUB_APP_PRIVATE_KEY_B64"])
                .ok()
                .context("invalid base64 GitHub App key")?,
        )
        .ok()
        .context("GitHub App key must decode to PEM")?;
        settings
            .connections
            .push(json!({"displayName":name,"appId":id,"privateKeyPem":pem}));
        settings.installation = Some(installation.to_owned());
    }
    if let Some(key) = fields.get("OPENAI_API_KEY") {
        settings
            .connections
            .push(json!({"displayName":name,"provider":"openai","capability":"llm","apiKey":key}));
    }
    if group(REGISTRY)? {
        let namespace = fields["GHCR_IMAGE_NAMESPACE"].trim_end_matches('/');
        let owner = namespace.strip_prefix("ghcr.io/").unwrap_or(namespace);
        ensure!(
            !owner.is_empty() && !owner.contains('/'),
            "GHCR_IMAGE_NAMESPACE must name a GitHub organization or account"
        );
        let pull = fields["GHCR_PULL_USERNAME"];
        settings.connections.push(json!({
            "displayName": name,
            "provider": "github",
            "capability": "container_registry",
            "registryDestination": format!("ghcr.io/{owner}"),
            "pullUsername": pull,
            "pushUsername": fields.get("GHCR_PUSH_USERNAME").copied().unwrap_or(pull),
            "pullToken": fields["GHCR_PULL_TOKEN"],
            "pushToken": fields["GHCR_PUSH_TOKEN"]
        }));
    }
    if group(SIGNER)? {
        let seed = fields["AYNI_ENV_CERTIFICATE_SIGNING_KEY"];
        ensure!(
            seed.len() == 64
                && seed
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "runtime signing key must be 64 lowercase hex characters"
        );
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&seed[i * 2..i * 2 + 2], 16)?;
        }
        let mut public = String::new();
        for byte in SigningKey::from_bytes(&bytes).verifying_key().to_bytes() {
            write!(public, "{byte:02x}")?;
        }
        settings.signer = Some((
            fields["AYNI_ENV_CERTIFICATE_KEY_ID"].to_owned(),
            seed.to_owned(),
            public,
        ));
    }
    ensure!(
        !settings.connections.is_empty() || settings.signer.is_some(),
        "no supported credentials in env file"
    );
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_literal_values_and_rejects_partial_groups_without_echoing_input() -> Result<()> {
        let result = parse(
            "export OPENAI_API_KEY='literal $HOME # value' # note\nOTHER=unused",
            "Local",
        )?;
        assert_eq!(result.connections[0]["apiKey"], "literal $HOME # value");
        let error = parse("GHCR_PULL_TOKEN=private", "Local")
            .err()
            .context("expected incomplete group")?;
        assert_eq!(error.to_string(), "missing GHCR_IMAGE_NAMESPACE");
        Ok(())
    }
}
