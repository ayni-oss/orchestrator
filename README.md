<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/site/public/ayni-orchestrator-dark.svg">
  <img src="docs/site/public/ayni-orchestrator.svg" alt="Ayni Orchestrator logo" width="64" height="64">
</picture>

# Ayni Orchestrator

Use the Rust CLI to describe a change, review a plan, authorize a coding run
and inspect its patch and evidence. Publication requires a separate approval.
A maintainer decides when to merge.

## Start locally

Follow the [installation guide](docs/site/installation.md) for Docker Desktop
prerequisites. From the checkout, start the development controller.

```sh
export DOCKER_CONTEXT=desktop-linux
cargo xtask dev
```

The controller builds the CLI and reconciles the backend. In another terminal
in the same checkout, wait for `ready` and list the projects.

```sh
cargo xtask dev status
export PATH="$PWD/target/debug:$PATH"
orchestrator project list
```

A fresh installation starts with an empty list. [Import connections](docs/site/installation.md#import-connections)
and [set up a project](docs/site/projects.md#set-up-a-project), or run
`orchestrator project use` to select an existing one. The [developer CLI guide](docs/technical/operations/developer-cli.md)
covers automation, approvals, recovery and exports.

Each command that needs the backend opens a temporary loopback connection
to the trusted v1 gRPC listener. The CLI is the only product interface. Local
startup requires neither Node.js nor the standalone Ayni executable.

## Product responsibilities

Workspaces define repository availability. Projects own goals and model settings.
Alpha will give project chat access to frozen source snapshots, prior decisions,
versioned skills and scoped MCP tools. A maintainer approves the plan, execution,
any environment build and each exact PR publication separately. Execution approval
covers ordinary build, test and repair rounds within the approved allowance.

Ayni owns tool integrations, exact locks, portable environments and code-quality
policy evaluation. Orchestrator owns planning, execution authority, isolation,
runtime publication, task coordination and retained delivery evidence. It consumes
Ayni contracts rather than duplicating adapter or lock semantics. Ayni is alpha's
first runtime path; custom containers remain future scope.

Alpha requires both passing managed Ayni quality and independent evidence of the
requested behavior. Execution, quality, acceptance, cleanup and PR publication
each have their own outcome.

## Current delivery boundary

The CLI supports workspace and project setup, repository selection, static
Ayni inspection, runtime preparation, scoped planning, coding runs, draft
publication and follow-up requests on the same PR. The [alpha roadmap](ROADMAP.md#delivery-sequence)
and [product contract](docs/technical/architecture/alpha-product.md) describe
the remaining qualification work, project chat and task graphs.

Runtime preparation implements bounded Kubernetes build, separate certification,
publication, independent content/managed checks, signing setup and recoverable
history. It requires an explicitly qualified profile, registry and trusted signer.
The default Docker Desktop profile remains disabled after failed network-policy
enforcement; a separate native-arm64 Cilium topology has Node component and
supervisor lifecycle evidence. See [runtime packaging](deploy/images/runtime-preparation/README.md)
for the exact tested envelope, released CLI prerequisites and live integration gaps.

Canonical v1 backend APIs implement durable conversations, isolated sessions,
immutable plan approval, frozen task attempts, managed quality, recovery,
dependency selections, draft publication and execution timelines.
`ValidatePlanVersion` separates approval blockers from each task’s run
prerequisites. `GetRepositoryReadiness` reports local repository eligibility.
`GetPlanRun` and the paged `GetProjectExecutionSnapshot` expose retained progress,
blockers and next actions.
These reads grant no authority.

`ReviewTaskPublication` exposes the destination and request before a separate
publication decision. A new signed publication requires verified candidate evidence.
The [self-development checks](docs/technical/operations/self-development.md)
distinguish implemented capabilities from live qualification.

Planning tools can research an immutable repository revision and retain source
citations. Reviewed Rust tasks can use linked repair attempts under one grant.
Dependent runs still require a trusted local helper and published upstream commits.

Conversation handoffs use JetStream; coding tasks use HTTP callbacks and supervisor
polling. The [task event direction](docs/technical/architecture/task-events.md)
extends durable orchestration while preserving PostgreSQL authority, explicit
permits and stale-worker fencing. Event transport alone does not establish capacity.

The [foundation roadmap archive](docs/technical/history/backend-foundation-roadmap.md)
retains M1–M8 provenance and acceptance limits. The [v1 API definitions](proto/README.md),
generated server bindings and optional HTTP gateway remain available for
future clients. The development controller leaves the gateway stopped.

## Documentation

- [Local quickstart](dev/LIVE.md) lists controller commands and [local development](docs/technical/operations/local-development.md) covers immutable deployments, runtime qualification and retained state.
- [Orchestrator handbook](docs/site/index.md) covers configuration, repository and project onboarding, and reviewed PR delivery.
- [Alpha workflow](docs/site/alpha.md) explains the intended workspace, project, task and PR experience.
- [Technical documentation](docs/technical/README.md) indexes current contracts and planned extensions.
- [Repository preparation](docs/technical/architecture/repository-preparation.md) defines source/runtime gates and Ayni boundaries.
- [Architecture](docs/technical/architecture/architecture.md) defines current ownership and durable execution.

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) for branch, review,
validation and publication rules. Interfaces remain v1 during alpha.
