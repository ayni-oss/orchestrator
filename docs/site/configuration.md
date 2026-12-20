# Configuration

The deployment enables capabilities. Shared connections grant access to
external services. Each project chooses its own model and limits. Each
coding run and GitHub write needs its own review.

## Shared connections

Use [connection import](installation.md#import-connections) to add or
refresh credentials on Docker Desktop. Supply only the groups you need.

| Connection | What to authorize |
| --- | --- |
| GitHub App | Install on the intended repositories. Grant **Contents** read access for inspection. Opening or updating a PR also requires write access to **Contents** and **Pull requests**. |
| GitHub Container Registry | Give the reader access to pull runtime images. An approved build also needs a writer with package push access. For `ayni-oss/sandbox` the namespace `ghcr.io/ayni-oss` resolves to `ghcr.io/ayni-oss/sandbox`. |
| OpenAI | Import a key for model discovery and authorized requests. Select a ready connection and a model in each project using `orchestrator project model`. |
| Ayni runtime signer | Import a signing seed for runtime certificates. Only the public key and key ID belong in the repository trust policy. |

### Runtime signing keys

Check the enabled signer IDs and trust matches with `orchestrator repo status REPO`
after inspection. Review the public key and ID before approving preparation.
Changing the signing key creates a separate signer. If the repository lacks
the trusted pair, follow [Set up a signer](repositories.md#set-up-a-signer).

## Local import fields

Use literal one-line assignments in the ignored `dev/.env`. Do not source
the file, print its contents or put credential values in shell arguments,
Helm values or version control.

| Group | Variables | Format |
| --- | --- | --- |
| Source | `GITHUB_APP_ID`, `GITHUB_APP_INSTALLATION_ID`, `GITHUB_APP_PRIVATE_KEY_B64` | Numeric App and installation IDs, and the base64-encoded App private key PEM. |
| Registry | `GHCR_IMAGE_NAMESPACE`, `GHCR_PULL_USERNAME`, `GHCR_PULL_TOKEN`, `GHCR_PUSH_TOKEN` | An owner or `ghcr.io/owner`. Set `GHCR_PUSH_USERNAME` if the writer uses a different account. |
| Model provider | `OPENAI_API_KEY` | API key for model discovery and authorized requests. |
| Runtime signer | `AYNI_ENV_CERTIFICATE_KEY_ID`, `AYNI_ENV_CERTIFICATE_SIGNING_KEY` | Repository trust key ID and private seed encoded as 64 lowercase hexadecimal characters. |

```sh
cargo xtask dev import --env-file dev/.env --name 'Local development'
```

Keep the same display name for a refresh. If validation fails, fix the
reported group and repeat the import. Matching imports reuse their receipts.
Importing a connection leaves repository selection, execution and publication
for separate decisions.

## Workspace and project settings

`orchestrator repo allow REPO` makes a catalog repository available to
projects in the selected workspace. `orchestrator repo attach REPO` associates
it with the current project. Check both with `orchestrator repo status REPO`.

Use `orchestrator project model` to inspect configuration and available
models. A new project starts with the scripted provider. Follow
[project setup](projects.md#set-up-a-project) to choose an OpenAI connection,
model and per-call token limits. The CLI preserves existing project
instructions and idle timeout when updating the model.

## Deployment settings

These are values on the `ayni-orchestrator` Helm chart. The Docker Desktop
wrapper nests them under `ayni-orchestrator`.

| Setting | Effect |
| --- | --- |
| `providers.openai.enabled` | Allows model traffic from the deployment. Enable this for model-backed runs. |
| `signerProvisioning.enabled` | Allows the control plane to generate or import runtime signing keys. |
| `runtimePreparation.enabled` | Enables the runtime preparation worker with its configured profile and pinned images. The base chart disables preparation by default. |
| `runtimePreparation.localDevelopment` | The local controller enables this with its pinned `linux/arm64` development profile. Review the platform and development status in the runtime preparation preview. Production use requires a qualified profile. |

### Pull request publication

List the repositories where the installed GitHub App may publish. Use
`orchestrator project list --json` and `orchestrator repo status REPO --json`
to find the workspace and catalog repository UUIDs. Supply the bot’s public
login, including `[bot]`, and its numeric GitHub **user ID** in quotes.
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
