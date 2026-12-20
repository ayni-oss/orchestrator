# Local development

Run `cargo xtask dev` or `make dev` from the Orchestrator checkout. The Rust
controller builds the CLI and reconciles the backend on Docker Desktop.
Keep it running. In a second terminal in the same checkout, wait for
`cargo xtask dev status` to report `ready`, then use the [CLI](developer-cli.md).

```sh
cargo xtask dev status
export PATH="$PWD/target/debug:$PATH"
orchestrator project list
```

Use Docker Desktop with the `docker-desktop` Kubernetes context, the native
arm64 kind node, Rust 1.94.0, Helm 4.1.1, kubectl and Docker Buildx. See
[installation prerequisites](../../site/installation.md#prerequisites).
The CLI uses temporary loopback gRPC forwarding. No persistent host
listener or JavaScript toolchain is required to run Orchestrator.

The application namespace is `ayni-orchestrator-live`. Its `-sessions` and
`-runtime` namespaces isolate managed workloads in the same
environment. Database, broker, credentials, execution ledgers and collector
spools persist across controller restarts. Startup does not delete environments.

On an empty cluster the controller creates only the designated application
namespace with its local ownership label. The first Helm installation uses
the normal migration init container to initialize the database. The controller
ignores cached component identities from a previous cluster during this first
build. A retained release still requires its Helm-owned control plane and the
read-only migration preflight for schema changes. An incomplete installation,
unowned namespace or missing release with retained volumes requires recovery.

## Commands

| Command | Result |
| --- | --- |
| `cargo xtask dev` | Start the controller, or report its current owner |
| `cargo xtask dev status` | Show checkout, branch, component build identities and readiness |
| `cargo xtask dev stop` | Stop application controllers and managed execution pods while retaining storage |
| `cargo xtask dev redeploy` | Reconcile the same environment again, including after a failed build |
| `target/debug/orchestrator project list` | Check access to the trusted control plane |

All checkouts share a per-user controller lock. Stop the current owner
before starting from another checkout. The CLI starts `kubectl port-forward`
to `deployment/control-plane` on a temporary `127.0.0.1` port and closes it
at command exit. For a manually forwarded listener, pass `--endpoint` with
its loopback gRPC address and use a separate `--state` file. The optional
server API adapter is outside the controller's startup path.

## Import credentials at installation

From the repository root, run `cargo xtask dev --env-file dev/.env` to install or reuse the Docker Desktop environment and import its connections. To configure an already deployed control plane, run `cargo xtask dev import --env-file dev/.env`. Both commands accept `--name "Local development"` after the file path. Use the existing display name to update that connection. Each provider has its own entry under the chosen name.

Install `grpcurl` for this option. The importer opens a temporary loopback connection to the deployed control plane in the existing namespace. It reads literal one-line assignments (optionally quoted), sends credential fields on standard input and validates each connection with its provider. Keep the file in the ignored `dev/.env` location. Normal startup uses retained credentials.

| Group | Variables |
| --- | --- |
| Read repositories | `GITHUB_APP_ID`, `GITHUB_APP_INSTALLATION_ID`, `GITHUB_APP_PRIVATE_KEY_B64` (base64 of the PEM file) |
| Project models | `OPENAI_API_KEY` |
| Container registry | `GHCR_IMAGE_NAMESPACE` (owner or `ghcr.io/owner`), `GHCR_PULL_USERNAME`, `GHCR_PULL_TOKEN`, `GHCR_PUSH_TOKEN`. Add `GHCR_PUSH_USERNAME` when the push token belongs to a different account. |
| Runtime signer | `AYNI_ENV_CERTIFICATE_KEY_ID`, `AYNI_ENV_CERTIFICATE_SIGNING_KEY` (64 lowercase hex characters) |

Supply complete groups as needed. Failed validation can be retried with the same command. Matching imports reuse their receipts. A changed signing key creates a separate signer whose public key can be reviewed against repository policy. The import identifies the selected GitHub installation and leaves repository selection, runtime execution and PR publication to their respective approval flows. Task PR publication uses a separate destination grant and the GitHub App on the selected source connection.

When another repository already trusts the same public key under a different
ID, review its full public key and ID before adding a second local signer.
Run `cargo xtask dev import-signer --env-file dev/.env --key-id ID --public-key HEX`
with that reviewed pair. This command requires the original enabled signer,
compares the public key derived from the file and rejects a conflicting or
disabled binding. It leaves other connections alone. Inspect the repository
again and select the trusted signer with `repo prepare --signer UUID`.

## Persistent local JetStream

The [local broker profile](../../../dev/charts/ayni-orchestrator-local/templates/jetstream.yaml)
keeps the command, report, decision and diagnostics streams in the owning
installation. Preserve the broker volume, identities and supervisor ledger
together. `cargo xtask test jetstream` and `cargo xtask test durability`
use disposable fixtures. See [operations](operations.md#backup-and-restore)
for retained state and recovery.

## Local build certificate

For local Orchestrator component builds behind an inspecting proxy, place the
approved public CA certificate in the ignored file `dev/.env.gateway-ca.pem`.
The development builder supplies it for Cargo downloads through a temporary
BuildKit mount. The outer application images use their normal root store.

For repository runtime builds, pass the approved public PEM to Helm using
`--set-file ayni-orchestrator.runtimePreparation.localBuildCA.certificate=/path/to/gateway.pem`.
Set `ayni-orchestrator.runtimePreparation.localBuildCA.subjectHash` with `--set-string` to
the eight-character result of `openssl x509 -in /path/to/gateway.pem -noout -subject_hash`.
The local builder trusts the CA for registry downloads and mounts it read-only during build steps.
Helm retains these settings for upgrades that reuse release values.

## Editing and recovery

If a fresh Docker Desktop installation reports an HTTP 500 from its registry
mirror while pulling a pinned broker image, inspect the failing Pod event and
the image name in the chart. With the verified repository name and digest from
that event, the native arm64 Docker Desktop node can reuse a successful host
pull. Check free space first. For each affected image set `ref` to the complete
`docker.io/owner/name@sha256:…` reference and run

```sh
docker --context desktop-linux image pull --platform linux/arm64 "$ref"
docker --context desktop-linux image save "$ref" |
  docker --context desktop-linux exec -i desktop-control-plane \
    ctr --namespace k8s.io images import --base-name "${ref%@*}" --digests --platform linux/arm64 -
docker --context desktop-linux exec desktop-control-plane \
  ctr --namespace k8s.io images ls | grep -F "$ref"
```

Verify the imported digest equals the pin and let Kubernetes retry. Keep
certificate verification enabled. Confirm the broker and provisioning job
succeed before using the deployment.

Backend, worker, collector and chart changes trigger a debounced rebuild.
The controller freezes the source, rebuilds affected components using
persistent compiler caches and rechecks source identity before rollout.
The CLI build uses `target/dev-cli` and stages the executable for
`target/debug/orchestrator`. A failed build leaves the previous CLI
available. Inspect the controller status before starting work.

New executions receive the updated image identities. Running executions
retain their frozen images, deadlines and authority fences. A deployment
rollout can interrupt an active CLI connection. Check `orchestrator pending`
before retrying a write. If the controller reports `restart_required`,
run `cargo xtask dev stop` followed by `cargo xtask dev`.

A retained installation gets a read-only checksum preflight before a
forward migration. On success the controller quiesces control-plane
admission and uses the migration init container before restoring services.
Changed applied migrations and future schema versions fail preflight.
Repair a migration failure forward. The controller never resets data or
automatically rolls back a partially applied schema.

## Debug logs and runtime workers

The development profile enables debug capture and pinned worker, executor
and verifier images. Use `orchestrator status`, `steps`, `quality` and
`evidence` for workflow outcomes. For log inventory and captured bytes use
the trusted [debug gRPC service](debug-capture-qualification.md#inspect-a-source).
Raw logs can contain private repository data. Preserve their access boundary.
Kubernetes API capture can miss rotation, rapid restarts and abrupt deletion.

Docker Desktop is **not qualified for NetworkPolicy enforcement**.
The development runtime profile does not change production chart defaults.
See [operations](operations.md) for deployment guidance.

## Validation

From the checkout, run the checks relevant to the change. Node.js 24.14.0
and pnpm 10.31.0 support the TypeScript gRPC contract and documentation
checks. Install the pinned packages before protocol validation.

```text
pnpm install --frozen-lockfile
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo xtask check tooling
cargo xtask check security
cargo xtask check api
cargo xtask check protocol
cargo xtask check charts
cargo xtask test unit
cargo xtask test loopback
cargo xtask test postgres
cargo xtask test jetstream
cargo xtask test durability
pnpm typecheck
pnpm test
pnpm docs:check
```

The protocol check also runs the retained TypeScript binding tests.
PostgreSQL and JetStream checks create and remove their own disposable
fixture containers. Protocol and schema generation use
`cargo xtask generate protocol` and `cargo xtask generate schema --write`.
Regenerate deterministic workload packs with `cargo xtask generate fixtures`.

With the single installation ready and `grpcurl` installed, run the
[deployed capture checks](debug-capture-qualification.md) serially.

```text
cargo xtask test deployment debug
cargo xtask test deployment recovery
```

Both use the acceptance lock, scoped test pods and direct gRPC reads.
Recovery deliberately restarts the log collector with its existing PVC.
The separate `cargo xtask test deployment topology` profile requires at
least two retained conversation fixtures, passing and failing managed
task fixtures and one publisher fixture. It fails on missing prerequisites.

## Managed task quality acceptance

For an authorized run on a [verified runtime](../../site/repositories.md#prepare-a-runtime),
retain the reviewed commit, lock, image digest, CLI inputs and receipts.
Use `orchestrator quality --attempt ID --json` for the retained result and
add `--output quality.json` to export the original Ayni artifact. Capture
[attempt evidence](task-acceptance.md#retain-one-attempt) separately for
each candidate. Check the managed result, independent acceptance and
publication receipt individually. Debug collection and fixture results
alone cannot establish live model execution or PR delivery.

## Transition cleanup

The retired `ayni-orchestrator-capture`, `-capture-sessions` and
`-capture-runtime` namespaces and their retained data were explicitly
selected for deletion during the earlier transition. Normal startup never
repeats that cleanup. Preserve the live namespace and retained storage.
Recover the owning environment if startup fails.

## Publication targets

For approved task publication, set `ayni-orchestrator.publication.enabled`
and configure [publication targets](../../site/configuration.md#pull-request-publication)
on the existing release. Each entry binds a workspace, catalog UUID, GitHub
clone URL and public App bot login and user ID. Obtain these last two values
from the GitHub bot profile for the installed App. Use one entry per repository,
including sandbox when qualifying it. Remove the old singleton settings and
any static publication credential reference before upgrading. Existing draft
receipts remain readable. Settle any in-flight legacy writes before changing
targets. Enable `providers.openai.enabled` separately for model egress.

The publisher obtains repository-scoped installation access after approval.
Project and task containers never receive it. Confirm the
[verified publication receipt](../architecture/task-publication.md#observation-and-validation)
against GitHub before treating a repository as qualified.
