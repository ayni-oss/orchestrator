# Installation

Use the Rust controller for a local Docker Desktop installation. It builds
the `orchestrator` CLI and starts the backend. Run the CLI from a second
terminal. For a trusted cluster with its own PostgreSQL and JetStream,
[install the backend with Helm](#install-the-backend-with-helm).

## Prerequisites

| Requirement | Local development profile |
| --- | --- |
| Kubernetes | Docker Desktop with Kubernetes 1.32 or later, the kind provisioner and one native arm64 node named `desktop-control-plane`. Use the `docker-desktop` Kubernetes context. |
| Toolchain | Git, Rust 1.94.0 with Cargo, Helm 4.1.1, kubectl, Docker with Buildx, curl and OpenSSL. Install `grpcurl` for connection import. |
| Storage | The builder pauses below 10 GiB free on the checkout filesystem, the home filesystem or the node’s container storage. Allow space for the first image builds. |
| Network | The first build downloads dependencies, release binaries and container images. Allow kubectl to open a temporary local port for each CLI connection. |

Contributors use Node.js and pnpm for the documentation site and server binding checks. Running
the CLI and backend does not require the standalone Ayni executable.

## Check the cluster

```sh
kubectl --context docker-desktop get nodes -L kubernetes.io/arch
```

Look for a `Ready` node with architecture `arm64`. On an empty cluster
the controller creates the application namespace, builds the images and
installs the release. The migration init container initializes the database.

For an existing installation, check ownership before starting.

```sh
kubectl --context docker-desktop get namespace ayni-orchestrator-live -L orchestrator.ayni.dev/environment
helm --kube-context docker-desktop -n ayni-orchestrator-live status ayni-orchestrator
kubectl --context docker-desktop -n ayni-orchestrator-live get deployment/control-plane
```

The namespace label should read `local` and the release should own the
deployment. If the namespace is unowned, the release is incomplete or
volumes remain without the release, recover the original installation.
The controller preserves retained storage and checks the existing schema
before applying migrations.

## Start the controller {#start-the-application}

Clone the alpha branch and set the Docker context in this terminal so
the builder and Kubernetes node use the same Docker Desktop installation.

```sh
git clone --branch alpha https://github.com/ayni-oss/orchestrator.git
cd orchestrator
export DOCKER_CONTEXT=desktop-linux
cargo xtask dev
```

Keep the controller running. It builds `target/debug/orchestrator` and
reconciles the `ayni-orchestrator` release in `ayni-orchestrator-live`.
One checkout owns the local installation. A second start reports its owner.
Restarting after a stop reuses the release and its retained data.

## Verify the installation

In a second terminal, run these checks from the same checkout.

```sh
cargo xtask dev status
kubectl --context docker-desktop -n ayni-orchestrator-live get pods
```

Wait for the controller phase to reach `ready`. Add the CLI to this
terminal’s path and check that it can read the project list.

```sh
export PATH="$PWD/target/debug:$PATH"
orchestrator --help
orchestrator project list
```

An empty list is normal on a fresh install. Each command that contacts the
server uses `kubectl` to forward a temporary port on `127.0.0.1` to the
control plane's gRPC port. The forward ends when the command exits.

Docker Desktop uses a development runtime profile. Production use requires
a separately qualified profile, including network policy enforcement.

The CLI remembers your selected project, conversation and attempts. Keep
the state file private because it can contain objectives, answers and
pending requests. Its default location is
`$XDG_STATE_HOME/ayni-orchestrator/cli/session.json`, with `~/.local/state`
as the fallback state directory. Use `--state PATH` for a separate session.

## Import connections

Store the complete [credential groups](configuration.md#local-import-fields)
you need in the ignored `dev/.env`. Keep it private. The importer reads
literal one-line assignments and validates the connections with each provider.

To install and import together, use this startup command in place of
`cargo xtask dev`.

```sh
cargo xtask dev --env-file dev/.env --name 'Local development'
```

To import or refresh connections while the deployment is running, use

```sh
cargo xtask dev import --env-file dev/.env --name 'Local development'
```

Reuse the connection display name when refreshing. Ordinary restarts reuse
stored connections. Next, [create a project](projects.md#set-up-a-project),
choose its model and [connect a repository](repositories.md#connect-source-access).

## Stop, restart and recover

| Situation | Action |
| --- | --- |
| Stop work | Run `cargo xtask dev stop`. The controller stops its host processes and application controllers and retains database, broker and connection data. |
| Resume or switch checkouts | After stopping, run `cargo xtask dev` from the intended checkout. Update your shell path to its `target/debug` directory. |
| Build failed or paused | Read `phase` and `message` in `cargo xtask dev status`. Correct the problem and run `cargo xtask dev redeploy` from the owning checkout. |
| Status reports `restart_required` | Stop and start the controller to pick up the changes. |
| A CLI request lost its connection | Check `orchestrator pending` and the server's status. Use `orchestrator resume` to repeat the retained request with its original key. |

## Install the backend with Helm

The standalone chart installs the control plane, conversation supervisor
and task supervisor. Use a trusted, isolated environment with private database
and broker networking. Build the matching CLI with
`cargo build --locked --bin orchestrator` from the same revision.

### Prepare the cluster and services

- Use Kubernetes 1.32 or later, Helm 4.1.1 and a dedicated release namespace of
  at most 54 characters. The installer needs permission to create the sibling
  `-sessions` namespace and its RBAC. Provide a network plugin that enforces
  NetworkPolicy and storage that can bind the supervisor’s 512 MiB ReadWriteOnce claim.
- Provide PostgreSQL with distinct migration and runtime login roles. Configure
  authenticated JetStream with the application and executor identities, workflow
  streams and durable consumers. The executor’s decision consumer must match
  its retained instance ID. The local chart provides the reference [database
  grants](https://github.com/ayni-oss/orchestrator/blob/alpha/dev/charts/ayni-orchestrator-local/templates/postgres.yaml)
  and [broker permissions and stream definitions](https://github.com/ayni-oss/orchestrator/blob/alpha/dev/charts/ayni-orchestrator-local/templates/jetstream.yaml).
- Make both component images available to the cluster. Build them from the
  same revision as the chart using the [component Dockerfiles](https://github.com/ayni-oss/orchestrator/tree/alpha/deploy/images).

Provision five distinct immutable Secrets in the release namespace. The
chart’s default names and required keys are listed below.

| Secret | Keys | Used by |
| --- | --- | --- |
| `workflow-postgres-migrator` | `url` | Migration init container |
| `workflow-postgres-runtime` | `url` | Control plane. The URL must authenticate as `postgres.runtimeRoleName`. |
| `workflow-jetstream-application` | `password` | Application broker identity |
| `workflow-jetstream-executor` | `password`, `instance-id`, `signing-seed-hex` | Executor broker identity and report signing |
| `workflow-session-authority` | `token` | Session and task authorization |

### Render, install and verify

From the Orchestrator checkout, copy the example below to
`operator-values.yaml`. Replace the image references with your built images
and the broker URL with your service address. Use the role and broker usernames
you provisioned. The [chart defaults](https://github.com/ayni-oss/orchestrator/blob/alpha/deploy/charts/ayni-orchestrator/values.yaml)
list the settings for alternative Secret names and optional capabilities.

```yaml
images:
  controlPlane: registry.example.org/orchestrator/control-plane:your-build
  conversationSupervisor: registry.example.org/orchestrator/conversation-supervisor:your-build
postgres:
  runtimeRoleName: ayni_runtime
jetstream:
  url: nats://jetstream:4222
  username: workflow-application
  executorUsername: workflow-executor
```

Set `ORCH_CONTEXT` to the intended Kubernetes context and `ORCH_NAMESPACE` to
the namespace containing the Secrets. Render and review the resources, then
install the release and wait for its workloads.

```sh
helm template ayni-orchestrator deploy/charts/ayni-orchestrator \
  --namespace "${ORCH_NAMESPACE:?}" --values operator-values.yaml
helm upgrade --install ayni-orchestrator deploy/charts/ayni-orchestrator \
  --kube-context "${ORCH_CONTEXT:?}" --namespace "$ORCH_NAMESPACE" \
  --values operator-values.yaml --wait --timeout 5m
kubectl --context "$ORCH_CONTEXT" -n "$ORCH_NAMESPACE" rollout status deployment/control-plane
kubectl --context "$ORCH_CONTEXT" -n "$ORCH_NAMESPACE" rollout status statefulset/conversation-supervisor
kubectl --context "$ORCH_CONTEXT" -n "$ORCH_NAMESPACE" rollout status deployment/task-supervisor
```

The control plane’s `/readyz` checks the database schema and runtime role.
Forward the Service and, in another terminal, run
`curl --fail http://127.0.0.1:18080/readyz` to check for HTTP 200.

```sh
kubectl --context "$ORCH_CONTEXT" -n "$ORCH_NAMESPACE" port-forward service/control-plane 18080:8080
```

To use the CLI against this deployment, keep a separate loopback gRPC
forward open. The example uses the chart's default trusted port.

```sh
kubectl --context "$ORCH_CONTEXT" -n "$ORCH_NAMESPACE" port-forward \
  --address 127.0.0.1 deployment/control-plane 15051:50051
```

In another terminal, use the same endpoint and private state file for
every command in this session. Keep the trusted API on loopback.

```sh
target/debug/orchestrator project list --endpoint http://127.0.0.1:15051 \
  --state "$HOME/.local/state/ayni-orchestrator/cli/cluster.json"
```
