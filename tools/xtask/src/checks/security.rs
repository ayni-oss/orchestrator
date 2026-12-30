use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::Value;
use std::fs;

pub fn check() -> Result<()> {
    let action = Regex::new(r"@([a-f0-9]{40})\s+#\s+(v[0-9]+\.[0-9]+\.[0-9]+|shared CI)$")?;
    for file in crate::command::files()?.iter().filter(|p| {
        p.starts_with(".github/workflows/")
            && (std::path::Path::new(&p)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("yml"))
                || std::path::Path::new(&p)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("yaml")))
    }) {
        let source = fs::read_to_string(file)?;
        ensure!(
            !source.contains("pull_request_target"),
            "{file}: pull_request_target is forbidden"
        );
        for line in source.lines() {
            if let Some((_, value)) = line
                .trim_start()
                .trim_start_matches("- ")
                .split_once("uses:")
            {
                let value = value.trim();
                ensure!(
                    value.starts_with("./") || action.is_match(value),
                    "{file}: action must have immutable SHA and release annotation: {value}"
                );
                if value.ends_with("shared CI") {
                    ensure!(
                        value.starts_with("ayni-oss/ayni/.github/actions/"),
                        "unexpected shared action owner"
                    );
                }
            }
        }
    }
    let pr = fs::read_to_string(".github/workflows/pr-validation.yml")?;
    ensure!(
        pr.contains("permissions: {}") && pr.contains("persist-credentials: false"),
        "PR permissions/checkout credentials are unsafe"
    );
    ensure!(
        !Regex::new(r"packages:\s*write")?.is_match(&pr),
        "PR validation may not write packages"
    );
    check_ayni_pins()?;
    println!("GitHub action permissions, Ayni pins and release locks passed");
    Ok(())
}

fn check_ayni_pins() -> Result<()> {
    let release: Value = serde_json::from_slice(&fs::read("tools/xtask/ayni-tool.json")?)?;
    for (key, length) in [
        ("source_revision", 40),
        ("library_revision", 40),
        ("linux_arm64_cli_sha256", 64),
        ("linux_amd64_archive_sha256", 64),
        ("linux_arm64_archive_sha256", 64),
    ] {
        let value = release[key].as_str().context("missing release pin")?;
        ensure!(
            value.len() == length
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid {key}"
        );
    }
    let version = release["cli_version"]
        .as_str()
        .context("missing CLI version")?;
    let revision = release["library_revision"]
        .as_str()
        .context("missing library revision")?;
    let library = release["library_version"]
        .as_str()
        .context("missing library version")?;
    let supported = Regex::new(r"^0\.18\.(0|[1-9][0-9]*)$")?;
    for patch in [version, library] {
        ensure!(
            supported.is_match(patch) && patch[5..].parse::<u64>().is_ok(),
            "expected stable 0.18.x pin"
        );
    }
    check_release_locks(version, library, revision)?;
    ensure!(
        Regex::new(r"^ghcr.io/ayni-oss/ayni-builder@sha256:[a-f0-9]{64}$")?.is_match(
            release["linux_arm64_executor_image"]
                .as_str()
                .unwrap_or_default()
        ),
        "executor is not pinned"
    );
    for file in [
        "backend/servers/control-plane/Cargo.toml",
        "backend/workers/runtime-preparation/Cargo.toml",
        "backend/workers/runtime-verifier/Cargo.toml",
    ] {
        let manifest: toml::Value = toml::from_str(&fs::read_to_string(file)?)?;
        for name in ["ayni-core", "ayni-environment"] {
            let dep = &manifest["dependencies"][name];
            ensure!(
                dep["git"].as_str() == Some("https://github.com/ayni-oss/ayni.git")
                    && dep["rev"].as_str() == Some(revision),
                "{file}: {name} differs from pinned Ayni library source"
            );
        }
    }
    Ok(())
}

fn check_release_locks(version: &str, library: &str, revision: &str) -> Result<()> {
    let cargo: toml::Value = toml::from_str(&fs::read_to_string("Cargo.lock")?)?;
    let packages = cargo["package"]
        .as_array()
        .context("missing Cargo packages")?;
    let source = format!("git+https://github.com/ayni-oss/ayni.git?rev={revision}#{revision}");
    for name in ["ayni-core", "ayni-environment", "ayni-adapters-common"] {
        let mut matches = packages.iter().filter(|p| p["name"].as_str() == Some(name));
        let package = matches
            .next()
            .with_context(|| format!("Cargo.lock: missing {name}"))?;
        ensure!(
            matches.next().is_none()
                && package["version"].as_str() == Some(library)
                && package.get("source").and_then(toml::Value::as_str) == Some(source.as_str()),
            "Cargo.lock: expected a single {name} at Ayni {library} ({revision})"
        );
    }
    for file in [
        ".ayni.lock",
        "dev/fixtures/runtime-preparation/source/.ayni.lock",
        "dev/fixtures/task-quality/source/.ayni.lock",
    ] {
        let lock: Value = serde_json::from_slice(&fs::read(file)?)?;
        ensure!(
            lock["ayni_version"] == version,
            "{file}: regenerate with Ayni {version}"
        );
    }
    Ok(())
}
