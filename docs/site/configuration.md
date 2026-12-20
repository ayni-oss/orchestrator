# Configuration

The deployment controls which operations Orchestrator can perform. Shared
connections identify the external accounts it can use. Workspaces select
repositories, and projects select a model and limits for their work.

## Shared connections

Open **Configuration** to manage these connections and signing keys.

| Location | Inputs | How Orchestrator uses them |
| --- | --- | --- |
| **Source control → GitHub** | GitHub App ID and private key | Discovers repositories visible to the installation. Grant **Contents** read access for inspection. Opening or updating a PR requires write access to **Contents** and **Pull requests** for the selected repository. |
| **Container registries → GitHub** | GHCR owner, pull and push usernames, and their classic personal access tokens | Pulls existing images for verification and pushes images for approved builds. For `ayni-oss/sandbox`, the destination `ghcr.io/ayni-oss` resolves to `ghcr.io/ayni-oss/sandbox`. Package permissions are checked during the pull or push. |
| **LLM providers → OpenAI** | OpenAI API key | Validation discovers the models available to that key. Projects select an enabled, validated connection and one of its discovered models. |
| **ayni** | Named runtime signer | Signs a runtime certificate during preparation. Commit the public key ID and public key under `environment.certificate.trusted_keys` in the repository’s `.ayni.toml`, regenerate `.ayni.lock` and inspect the new commit. |

### Runtime signing keys

Under **ayni → Add signing key**, generate a key, download a one-time backup
when generating it, or import an existing seed. The advanced option references
a Secret already provisioned by an administrator. The repository trust entry
contains the public key and its name. Renaming a signer preserves the signing
material and requires an updated trust entry and regenerated lock for future
preparations. After an interrupted setup, **Recover signer setup** resumes the
original request.

Under **ayni → Runtime defaults**, the default registry and signing key are
browser preferences. They prefill a repository’s first selection. Each
preparation uses its reviewed settings and build allowance. See
[repository onboarding](repositories.md).

## Local import fields

The local importer accepts complete groups of literal one-line assignments in
the Git-ignored `dev/.env`. Supply the groups needed by your installation.
Use the same connection display name when refreshing credentials. See
[installation and connection import](installation.md).

| Group | Variables | Format |
| --- | --- | --- |
| Source | `GITHUB_APP_ID`, `GITHUB_APP_INSTALLATION_ID`, `GITHUB_APP_PRIVATE_KEY_B64` | Numeric App and installation IDs, and the base64-encoded App private key PEM. |
| Registry | `GHCR_IMAGE_NAMESPACE`, `GHCR_PULL_USERNAME`, `GHCR_PULL_TOKEN`, `GHCR_PUSH_TOKEN` | An owner or `ghcr.io/owner`. Set `GHCR_PUSH_USERNAME` if the writer uses a different account. |
| Model provider | `OPENAI_API_KEY` | API key for model discovery and authorized requests. |
| Runtime signer | `AYNI_ENV_CERTIFICATE_KEY_ID`, `AYNI_ENV_CERTIFICATE_SIGNING_KEY` | Repository trust key ID and private seed encoded as 64 lowercase hexadecimal characters. |

## Workspace and project settings

**Workspace settings → Workspace repositories** makes a catalog repository
available to every project in that workspace. A change request selects one
of those repositories and the files the worker may read and edit.

**Project settings → Agent configuration** stores the LLM connection, model,
instructions, input, output and total token budgets, and idle timeout. The
total budget must cover the sum of input and output budgets. See
[project setup](projects.md).

## Deployment settings

These are values on the `ayni-orchestrator` Helm chart. The Docker Desktop
wrapper nests them under `ayni-orchestrator`.

| Setting | Effect |
| --- | --- |
| `providers.openai.enabled` | Allows model traffic from the deployment. Enable this for model-backed runs. |
| `signerProvisioning.enabled` | Allows the control plane to generate or import runtime signing keys. |
| `runtimePreparation.enabled` | Enables the runtime preparation worker with its configured profile and pinned images. The base chart disables preparation by default. |
| `runtimePreparation.localDevelopment` | The local controller enables this with its pinned `linux/arm64` development profile. **Configuration → ayni → Runtime worker profile** shows the platform, executor image and development status. Production use requires a qualified profile. |

### Pull request publication

List the repositories where the installed GitHub App may publish. Copy each
workspace and catalog repository UUID from the application URLs. Use the bot’s
public login, including `[bot]`, and its numeric GitHub **user ID** in quotes.
The App ID and installation ID identify different resources. Confirm that the
bot is authorized to sign off contributions under your project’s DCO policy.

```yaml
ayni-orchestrator:
  publication:
    enabled: true
    targets:
      - workspaceId: "<workspace UUID>"
        catalogRepositoryId: "<Ayni catalog UUID>"
        repository: "https://github.com/ayni-oss/ayni.git"
        botLogin: "example-app[bot]"
        botUserId: "12345"
      - workspaceId: "<workspace UUID>"
        catalogRepositoryId: "<Orchestrator catalog UUID>"
        repository: "https://github.com/ayni-oss/orchestrator.git"
        botLogin: "example-app[bot]"
        botUserId: "12345"
```

Replace the example identities with your installation’s public details. Keep
only the entries you intend to authorize. The publisher obtains access to one
repository after approval. Project and task containers never receive its token.
See [pull request delivery](delivery.md).

### Local builds behind a TLS-inspecting proxy

For component image builds, place the approved public CA certificate in
`dev/.env.gateway-ca.pem`. Runtime image builds have a separate trust setting
in the local development profile. On the local chart release, set
`ayni-orchestrator.runtimePreparation.localBuildCA.certificate` to the public
PEM contents and `ayni-orchestrator.runtimePreparation.localBuildCA.subjectHash`
to the eight-character output of the following command.

```sh
openssl x509 -in dev/.env.gateway-ca.pem -noout -subject_hash
```
