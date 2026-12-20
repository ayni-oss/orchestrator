//! Write protection for ordinary coding grants. The worker also enforces
//! project-specific input names discovered from the frozen environment lock.

/// Read selection is a separate permission. Never use this predicate to turn
/// the absence of an authorized edit into permission to read a file.
#[must_use]
pub fn protected_input(path: &str) -> bool {
    path.split('/').any(|component| {
        let name = component.to_ascii_lowercase();
        credentials(&name) || environment(&name) || policy(&name)
    })
}

/// Conventional credential-bearing names, independent of dependency manifests.
#[must_use]
pub fn credential_input(path: &str) -> bool {
    path.split('/')
        .any(|component| credentials(&component.to_ascii_lowercase()))
}

fn credentials(name: &str) -> bool {
    const EXACT: &[&str] = &[
        ".env",
        ".envrc",
        ".netrc",
        "_netrc",
        ".npmrc",
        ".pypirc",
        ".git-credentials",
        ".ssh",
        ".gnupg",
        ".aws",
        ".azure",
        ".kube",
        ".docker",
        ".configstore",
        "id_rsa",
        "id_ecdsa",
        "id_ed25519",
        "id_dsa",
        "credentials",
        "secrets",
        "kubeconfig",
    ];
    const SUFFIX: &[&str] = &[
        ".env",
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        ".jks",
        ".keystore",
        ".gpg",
        ".crt",
        ".cer",
        ".der",
        ".token",
    ];
    const SENSITIVE: &[&str] = &[
        "credentials",
        "secret",
        "password",
        "service-account",
        "service_account",
        "private-key",
        "private_key",
        "access-token",
    ];
    EXACT.contains(&name)
        || name.starts_with(".env.")
        || name.rsplit_once('.').is_some_and(|(_, ext)| ext == "envrc")
        || SUFFIX.iter().any(|suffix| name.ends_with(suffix))
        || (SENSITIVE.iter().any(|word| name.contains(word))
            && name.rsplit_once('.').is_none_or(|(_, ext)| {
                matches!(
                    ext,
                    "json" | "yaml" | "yml" | "toml" | "properties" | "ini" | "txt" | "xml" | "env"
                )
            }))
}

fn environment(name: &str) -> bool {
    const EXACT: &[&str] = &[
        ".cargo",
        "cargo.toml",
        "rust-toolchain",
        "rust-toolchain.toml",
        "build.rs",
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-workspace.yaml",
        "pnpm-lock.yaml",
        "pnpm-lock.yml",
        ".yarnrc",
        ".yarnrc.yml",
        ".yarn",
        "bun.lockb",
        "bunfig.toml",
        "deno.json",
        "deno.jsonc",
        "go.mod",
        "go.sum",
        "go.work",
        "go.work.sum",
        "gopkg.toml",
        "pyproject.toml",
        "pipfile",
        "pip.conf",
        "setup.py",
        "setup.cfg",
        "environment.yml",
        "environment.yaml",
        "pom.xml",
        "settings.xml",
        "gradle.properties",
        "gradle",
        "gradlew",
        "gradlew.bat",
        "mvnw",
        ".mvn",
        "gemfile",
        "podfile",
        "package.swift",
        "package.resolved",
        "composer.json",
        "global.json",
        "nuget.config",
        "packages.config",
        "packages.lock.json",
        "directory.packages.props",
        "directory.build.props",
        "mise.toml",
        ".mise.toml",
        ".tool-versions",
        ".node-version",
        ".nvmrc",
        ".python-version",
        "dockerfile",
        ".dockerignore",
        "makefile",
        "cmakelists.txt",
    ];
    const SUFFIX: &[&str] = &[
        ".lock",
        ".lockfile",
        ".gradle",
        ".gradle.kts",
        ".versions.toml",
        ".csproj",
        ".vbproj",
        ".fsproj",
        ".gemspec",
    ];
    EXACT.contains(&name)
        || SUFFIX.iter().any(|suffix| name.ends_with(suffix))
        || ((name.starts_with("requirements") || name.starts_with("constraints"))
            && matches!(name.rsplit_once('.'), Some((_, "in" | "txt"))))
}

fn policy(name: &str) -> bool {
    const EXACT: &[&str] = &[
        ".git",
        ".github",
        ".gitlab",
        ".gitlab-ci.yml",
        ".circleci",
        ".buildkite",
        ".pre-commit-config.yaml",
        ".gitmodules",
        ".gitattributes",
        ".gitignore",
        ".gitconfig",
        "jenkinsfile",
        "azure-pipelines.yml",
        ".ayni",
        ".ayni.toml",
        "ayni.toml",
        "clippy.toml",
        ".clippy.toml",
        "rustfmt.toml",
        ".rustfmt.toml",
        ".coveragerc",
        "codecov.yml",
        ".codecov.yml",
        "pytest.ini",
        "ruff.toml",
        ".ruff.toml",
        "tox.ini",
        "nextest.toml",
        "tsconfig.json",
        "detekt.yml",
        "detekt.yaml",
        "sonar-project.properties",
    ];
    const PREFIX: &[&str] = &[
        ".ayni.",
        ".eslintrc",
        "eslint.config.",
        ".prettierrc",
        ".golangci.",
        "jest.config.",
        "vitest.config.",
    ];
    EXACT.contains(&name) || PREFIX.iter().any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn write_boundaries_cover_nested_credentials_manifests_locks_and_quality() {
        for path in [
            "dev/.env.production",
            "deploy/credentials.json",
            "sub/id_ed25519",
            "nested/Signing.KEY",
            "x/pyproject.toml",
            "nested/requirements-dev.txt",
            "client/package.json",
            "api/go.mod",
            "android/app/build.gradle.kts",
            "android/gradle/libs.versions.toml",
            "root/CARGO.TOML",
            ".github/workflows/test.yml",
            "sub/.ayni.toml",
            "lib/X.lock",
            "pnpm-lock.yaml",
            "client/package-lock.json",
            "node/.npmrc",
            "dist/.cargo/config.toml",
            "nest/ruff.toml",
        ] {
            assert!(protected_input(path), "{path}");
        }
        for path in [
            "src/credentials.rs",
            "README.md",
            "core/src/language.rs",
            "tests/ceil_div.rs",
        ] {
            assert!(!protected_input(path), "{path}");
        }
    }
}
