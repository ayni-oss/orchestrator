<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/site/public/ayni-orchestrator-dark.svg">
  <img src="docs/site/public/ayni-orchestrator.svg" alt="Ayni Orchestrator logo" width="64" height="64">
</picture>

# Ayni Orchestrator

Ayni Orchestrator aims to take a project from a conversation and a reviewed plan
through autonomous coding, testing and repair to reviewable pull requests. Tasks
can run alone, in sequence or as a dependency graph. The plan chooses their PR
layout. Humans retain merge authority.

The [alpha roadmap](ROADMAP.md#delivery-sequence) starts with one independently
verified task in one repository. A generated Rust gRPC client must demonstrate the
complete workflow, including recovery and multi-repository delivery, before new
UI work begins. The [alpha product contract](docs/technical/architecture/alpha-product.md)
also requires the full journey in the current web application.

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

The sole [web application](apps/web/README.md) provides workspace/project creation,
named GitHub/GHCR/OpenAI configuration, repository discovery/catalog, workspace
availability, project model settings and exact-commit static Ayni inspection.
Local Project Requests supports a scoped plan, a reviewed coding run, a draft PR
and a revision on that PR. Full project chat and graph journeys remain planned.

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
publication decision. The current gate checks the completed patch and managed
quality. Independent behavioral checks remain planned.

Planning tools currently read instructions, project facts and conversation history.
Coding uses a single bounded file-proposal pass. The server acquires source for
reviewed single-repository runs. Dependent runs still require a trusted local
helper and published upstream commits.

Conversation handoffs use JetStream; coding tasks use HTTP callbacks and supervisor
polling. The [task event direction](docs/technical/architecture/task-events.md)
extends durable orchestration while preserving PostgreSQL authority, explicit
permits and stale-worker fencing. Event transport alone does not establish capacity.

The [foundation roadmap archive](docs/technical/history/backend-foundation-roadmap.md)
retains M1–M8 provenance and acceptance limits. Current-source browser qualification
must replace retired console coverage. Fixture/provider protocol tests do not
establish autonomous coding, live forge publication or production readiness.

## Local development and documentation

Use the [developer CLI](docs/technical/operations/developer-cli.md) to review
plans, authorize a coding run, watch progress and export a patch and evidence.
Build it with `cargo build --locked --bin orchestrator`. The client connects to
the same local service as the web application.

For the local installation prerequisites, startup commands and readiness checks,
see [Installation](docs/site/installation.md). The web application listens on
http://127.0.0.1:5174. See the [local quickstart](dev/LIVE.md) for controller commands,
and the [local development guide](docs/technical/operations/local-development.md)
for immutable deployments, runtime qualification and retained-state operations.

- [Orchestrator handbook](docs/site/index.md) covers configuration, repository and project onboarding, and reviewed PR delivery.
- [Alpha workflow](docs/site/alpha.md) explains the intended workspace, project, task and PR experience.
- [Technical documentation](docs/technical/README.md) indexes current contracts and planned extensions.
- [Repository preparation](docs/technical/architecture/repository-preparation.md) defines source/runtime gates and Ayni boundaries.
- [Architecture](docs/technical/architecture/architecture.md) defines current ownership and durable execution.

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md) for branch, review,
validation and publication rules. Interfaces remain v1 during alpha; old SQLite
workflow, BFF and retired frontend paths are not compatibility requirements.
