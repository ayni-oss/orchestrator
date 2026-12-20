# Technical documentation

Use the [developer CLI](operations/developer-cli.md) to operate Orchestrator.
Start with [local development](operations/local-development.md) for the
Docker Desktop backend. Run the [Ayni 0.18 onboarding test](operations/runtime-onboarding-test.md)
before [verifying a change](operations/self-development.md).
The [operator handbook](../site/index.md) covers everyday use.

The Rust CLI talks directly to trusted v1 gRPC. Each command that needs the
local deployment opens a temporary loopback forward. PostgreSQL retains
decisions and results across CLI sessions. The [protocol tooling](../../proto/README.md)
covers the canonical service definitions, Rust descriptors and TypeScript
bindings retained for API consumers.

## Alpha delivery direction

The [roadmap](../../ROADMAP.md#delivery-sequence) distinguishes implemented
paths from planned behavior and outstanding qualification.

- [Alpha product contract](architecture/alpha-product.md) covers project context, autonomy, task graphs, environment changes and PR layout.
- [Task event direction](architecture/task-events.md) describes the transition to durable command, report and decision delivery for coding tasks.
- [Repository delivery plan](research/repository-runtime-workspace-delivery.md) records setup, workspace scope, runtime handoff and qualification scenarios.

## Current implementation

### Services and data

- [Architecture](architecture/architecture.md) and [code organization](architecture/code-organization.md) define authority, transactions, projections and component ownership.
- [Operations](operations/operations.md) covers startup, probes, migrations, credentials, backup and failure handling.
- [Integration connections](architecture/integration-connections.md) and [project workspace](architecture/project-workspace.md) cover shared connections, workspace access and project scope.
- [Repository preparation](architecture/repository-preparation.md) and [Kubernetes runtime preparation](architecture/runtime-preparation.md) cover inspected commits, public signer trust and verified images.

### Conversations, plans and tasks

- [Conversation execution](architecture/conversation-execution.md) and [provider requests](architecture/provider-requests.md) cover isolated sessions, frozen inputs, token reservations and uncertain results.
- [Agent plan proposals](architecture/agent-proposals.md), [plan review](architecture/plan-review.md) and [task admission](architecture/task-admission.md) describe proposal provenance, immutable versions and approval receipts.
- [Task dependencies](architecture/task-dependencies.md) and [execution preparation](architecture/task-execution.md) cover exact upstream selections and frozen attempts.
- [Isolated task execution](architecture/isolated-task-execution.md) and [task quality](architecture/task-quality.md) cover dispatch, cancellation and managed Ayni checks.
- [Task feedback](architecture/task-feedback.md), [project continuity](architecture/project-continuity.md) and [recovery review](architecture/task-recovery.md) cover task results, saved work and continued attempts.
- [Task draft publication](architecture/task-publication.md) describes repository-scoped authority, commit verification and recovery of the original PR.

### Observation and acceptance

- [Execution timeline](architecture/execution-timeline.md) covers retained transitions and history. [Execution tracing](operations/execution-tracing.md) covers optional OTLP export.
- [Debug capture qualification](operations/debug-capture-qualification.md) covers direct gRPC log reads and collector restarts.
- [Conversation](operations/conversation-acceptance.md), [plan](operations/plan-acceptance.md) and [task](operations/task-acceptance.md) checks describe what each fixture establishes and which CLI receipts to retain.
- [Operational](operations/operational-acceptance.md), [recovery](operations/recovery-acceptance.md) and [observable execution](operations/observable-execution-acceptance.md) checks separate local evidence from live qualification.

## Foundation contracts and research

- [Plans and approval](architecture/plans-and-approval.md) and [M3 delivery plan](research/project-workflow-m3-delivery-plan.md) record the scope of immutable review and admission.
- [M4 delivery plan](research/project-workflow-m4-delivery-plan.md) and [M6 delivery plan](research/project-workflow-m6-delivery-plan.md) cover execution, publication and continued attempts.
- [Scoped MCP integrations](architecture/mcp-integrations.md) and [M7 delivery plan](research/project-workflow-m7-delivery-plan.md) cover frozen tool grants and project continuity.
- [M1 durable foundation](research/project-workflow-m1-durable-foundation.md), [acceptance evidence](research/project-workflow-m1-acceptance-evidence.md) and [feasibility evidence](research/project-workflow-m1-feasibility-evidence.md) record the original implementation gates.
- [Refactor runbook](research/project-workflow-refactor-runbook.md) and [design worksheets](research/project-workflow-design-worksheets.md) preserve investigation history.

The [event-platform history](history/event-platform/index.md) and
[backend foundation roadmap archive](history/backend-foundation-roadmap.md)
contain dated evidence. Use the current acceptance guides to qualify a new
revision. [Documentation authoring](contributing/documentation.md) defines
the audience boundary.
