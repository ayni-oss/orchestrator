# Local development

Run `cargo xtask dev` (or `make dev`) from the Orchestrator checkout and open
**http://127.0.0.1:5174**. This is the only development application. The Rust
controller owns Vite, the loopback gateway at port 3000, port forwarding, image
builds and Kubernetes reconciliation.

Use Docker Desktop with its `docker-desktop` Kubernetes context, Rust 1.94.0,
Node 24.14.0, pnpm 10.31.0 and Helm 4.1.1. Local runtime images currently require
the native arm64 Desktop node. The controller checks these prerequisites and
never falls back to another Kubernetes context, namespace or frontend port.

The application namespace is `ayni-orchestrator-live`. Its `-sessions` and
`-runtime` namespaces isolate managed workloads; they are parts of the same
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
| `cargo xtask dev` | Start the singleton, or report its current owner and URL |
| `cargo xtask dev status` | Show checkout, branch, component build identities and readiness |
| `cargo xtask dev stop` | Stop owned host processes and application controllers; retain storage |
| `cargo xtask dev redeploy` | Reconcile the same environment again, including after a failed build |

The controller holds a per-user OS lock shared by all checkouts. Stop the current
owner before starting from another checkout. An occupied port is an error with
no fallback URL. The compact development indicator in the frontend shows the
checkout, branch, backend phase and gateway state. Its `/__dev/status` endpoint
exists only on the development gateway and is not a workflow API.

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

## Local build certificate

For a TLS-inspecting network, pass the approved public PEM to Helm using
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

Frontend components and CSS use Vite HMR. Backend, worker, collector and chart
changes are debounced. The controller freezes source files, rebuilds affected
components using persistent compiler caches and checks source identity before
rollout. Edits made during compilation queue another build. Compilation failure
leaves the installed backend available and appears in development status.

New executions receive the updated image identities. Running executions retain
their frozen images, deadlines and authority fences. Gateway forwarding selects
a ready control-plane pod and reconnects when that pod changes. Changes to the
controller itself require `cargo xtask dev stop` followed by `cargo xtask dev`;
status reports this explicitly.

Forward migration edits trigger a build and a read-only retained-checksum
preflight. On success the controller quiesces control-plane admission and runs
the normal migration init container before restoring services. The frontend
stays at the same URL. Changed applied migrations or future schema versions
fail preflight. A migration failure remains visible; repair forward. The
controller never resets data or automatically rolls back a partially applied
schema.

## Debug logs and runtime workers

Development always enables debug capture and the pinned local runtime profile.
Open **Debug → Logs** to inspect managed sources and retained output. Raw debug
output is accessible only through the existing local console boundary. API-only
Kubernetes capture can miss rotation, rapid restarts and abrupt deletion; the
source coverage state records gaps and uncertainty.

The local profile supplies pinned worker, executor and verifier images. Docker
Desktop is **not qualified for NetworkPolicy enforcement**. Enabling runtime
builds here does not establish isolation qualification or change production
chart defaults. Production deployment guidance remains in
[operations](operations.md).

## Validation

Infrastructure and fixture orchestration belong to Rust. Svelte/TypeScript
application tests and browser assertions remain in the frontend. Workload inputs
under `dev/fixtures/*/source` are example repositories, not supporting runners.

```text
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo xtask check tooling
cargo xtask check security
cargo xtask check api
cargo xtask check protocol
cargo xtask check charts
cargo xtask test unit
cargo xtask test frontend
cargo xtask test loopback
cargo xtask test postgres
cargo xtask test jetstream
cargo xtask test durability
pnpm typecheck
pnpm web:build
pnpm docs:check
```

PostgreSQL and JetStream integration checks own disposable fixture containers,
not development stacks. They use public fixture credentials and remove only
the containers they created. Protocol and schema generation use
`cargo xtask generate protocol` and `cargo xtask generate schema --write`.
Regenerate deterministic workload packs with `cargo xtask generate fixtures`.

With the singleton running, deployed checks run serially under a separate lock:

```text
cargo xtask test deployment debug
cargo xtask test deployment recovery
cargo xtask test deployment browser
cargo xtask test deployment hmr
```

Debug/recovery checks create named test pods and remove those exact pods.
Browser acceptance seeds synthetic connection/repository/workspace records in
the canonical database and retains their evidence. It never uses real provider
credentials. UI-only response fixtures use browser interception and start no
servers. The HMR check temporarily edits a component and CSS, restoring their
original bytes in cleanup; do not edit those two files during this check.

`cargo xtask test deployment topology` requires two retained conversation and
task fixtures plus a publisher fixture. It fails when those prerequisites are
missing; an empty inventory cannot prove isolation. The former combined M4/M6/M8
browser harnesses had already been retired. Their historical reports do not
qualify current UI behavior. Backend recovery, publication and admission
contracts remain covered by the Rust PostgreSQL, worker and durable-handoff
suites; new product qualification must name the scenarios actually exercised.

## Transition cleanup

The retired `ayni-orchestrator-capture`, `-capture-sessions` and
`-capture-runtime` namespaces and their retained data were explicitly selected
for deletion. The old 5176 and orphan test frontends were stopped. Normal dev
startup never repeats that discovery or deletion. Keep the live namespace and
its retained storage; do not create a second stack to work around a failure.

For local Orchestrator component builds behind an inspecting proxy, place the
approved public CA certificate in the ignored file `dev/.env.gateway-ca.pem`.
The development builder supplies it for Cargo downloads through a temporary
BuildKit mount. The outer application images use their normal root store.
The gateway build drops its temporary Cargo target after installing the binary.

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
