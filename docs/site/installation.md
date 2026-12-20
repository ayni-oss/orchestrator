# Installation

To run the web application, start the local controller against a running
Docker Desktop installation. It builds the images, updates the release and
serves the application on loopback. For a backend-only installation on a
trusted cluster with its own PostgreSQL and JetStream services, follow
[Install the backend with Helm](#install-the-backend-with-helm).

## Prerequisites

| Requirement | Local development profile |
| --- | --- |
| Kubernetes | Docker Desktop with Kubernetes 1.32 or later, the kind provisioner and one native arm64 node named `desktop-control-plane`. The Kubernetes context is `docker-desktop`. |
| Toolchain | Git, Rust 1.94.0 with Cargo, Node.js 24.14.0, pnpm 10.31.0, Helm 4.1.1, kubectl, Docker with Buildx, curl and OpenSSL. Install `grpcurl` if you plan to import connections from a file. |
| Storage | The builder pauses below 10 GiB free on the checkout filesystem, the home filesystem or the node’s container storage. Allow room for the first image builds. |
| Network | The first build downloads dependencies, release binaries and container images. The controller needs local ports 5174 for the web application and 3000 for the gateway. |

## Check the cluster

Check the node before starting the controller.

```sh
kubectl --context docker-desktop get nodes -L kubernetes.io/arch
```

The node should be `Ready` and `arm64`. On an empty cluster the controller
creates the local namespace and installs the release. On a cluster with an
existing installation, check ownership and the running deployment.

```sh
kubectl --context docker-desktop get namespace ayni-orchestrator-live -L orchestrator.ayni.dev/environment
helm --kube-context docker-desktop -n ayni-orchestrator-live status ayni-orchestrator
kubectl --context docker-desktop -n ayni-orchestrator-live get deployment/control-plane
```

The namespace label should read `local` and the release should own the
Deployment. If volumes remain without the release, restore the original
installation before starting. The controller will preserve the volumes.

## Start the application

Clone the alpha branch and run these commands from its checkout. Set the Docker
context in this terminal so image builds and the Kubernetes node use the same
Docker Desktop installation.

```sh
git clone --branch alpha https://github.com/ayni-oss/orchestrator.git
cd orchestrator
export DOCKER_CONTEXT=desktop-linux
cargo xtask dev
```

On the first run from this checkout, the controller installs the locked frontend
dependencies, builds the component and runtime images, and reconciles the
`ayni-orchestrator` release in `ayni-orchestrator-live`. Keep this terminal open. Running the
same command while the controller is active reports the owning checkout and
URL. Starting after a stop reuses the release and its retained data.

## Verify the installation

In another terminal, run these checks from the same checkout.

```sh
cargo xtask dev status
kubectl --context docker-desktop -n ayni-orchestrator-live get pods
```

Look for `controller_running` set to `true`, phase `ready`, and a `gateway` value
beginning with `Forwarding`. Open the [local Orchestrator application](http://127.0.0.1:5174)
and verify that **All workspaces** loads. This checks the installation even
when the workspace list is empty.

Docker Desktop uses the development runtime profile. A verified repository
image appears as **Development runtime ready**. Production use requires a
separately qualified deployment profile, including network policy enforcement.

## Import connections

You can configure providers in the application or import complete credential
groups from the Git-ignored `dev/.env`. The importer reads literal one-line
assignments and validates each connection with its provider. Pass the file
path to the command and keep credential values in the file.
See the [configuration reference](configuration.md) for variable names and permissions.

Start the controller and import the file together when the credentials are ready.

```sh
cargo xtask dev --env-file dev/.env --name 'Local development'
```

Use the import subcommand to update connections on a running installation.

```sh
cargo xtask dev import --env-file dev/.env --name 'Local development'
```

Use the existing connection name when refreshing it. Ordinary restarts reuse
the stored connections.

## Stop, restart and recover

| Situation | Action |
| --- | --- |
| Stop the local environment | Run `cargo xtask dev stop`. This stops the host processes and application controllers and retains database, broker and connection data. |
| Resume or switch to another checkout | After stopping, run `cargo xtask dev` from the intended checkout. One controller owns the local environment at a time. |
| Build failed or paused | Read `phase` and `message` in `cargo xtask dev status`. Fix the reported problem, then run `cargo xtask dev redeploy` from the owning checkout. |
| Status reports `restart_required` | Run `cargo xtask dev stop` and then `cargo xtask dev` to pick up the changed controller. |

Once the application is ready, [connect a repository](repositories.md) or
[create a project](projects.md#set-up-a-project).

## Install the backend with Helm

The standalone chart installs the control plane, conversation supervisor
and task supervisor. The web application and its loopback gateway belong to
the Docker Desktop controller. This backend profile is intended for a trusted,
isolated environment with private database and broker networking.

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
