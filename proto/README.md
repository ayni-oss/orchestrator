# Private orchestrator API

The canonical package is `ayni.orchestrator.v1`. M1 records the intentional breaking baseline `workflow-m1-private-v1` in `BASELINE`.

## Control-plane listeners

The trusted workflow listener binds to pod loopback, by default at
`127.0.0.1:50051`. Clients can discover its registered services through gRPC
reflection and query their serving status through gRPC health checks.

| Workflow service | Responsibility | RPC definitions |
| --- | --- | --- |
| `ProjectService` | Workspaces, projects, goals, agent configuration and frozen turn inputs | [projects.proto](ayni/orchestrator/v1/projects.proto) |
| `ProjectConversationService` | Conversation history and watches, sessions, plan approval, task execution, recovery and PR publication | [project_conversations.proto](ayni/orchestrator/v1/project_conversations.proto) |
| `ConnectionService` | Integration configuration, validation and operation receipts | [connections.proto](ayni/orchestrator/v1/connections.proto) |
| `RepositoryService` | GitHub discovery, catalog and project membership, branch resolution and exact-commit static inspection | [repositories.proto](ayni/orchestrator/v1/repositories.proto) |
| `RuntimePreparationService` | Signer configuration, preparation approval, verification status, cancellation, retries and receipts | [runtime_preparation.proto](ayni/orchestrator/v1/runtime_preparation.proto) |
| `DebugLogsService` | Debug capabilities, retained log sources, reads and watches | [telemetry.proto](ayni/orchestrator/v1/telemetry.proto) |

`ExecutionTelemetryService.ExchangeTelemetry` runs on a separate authenticated
worker listener. The CLI connects directly to the trusted workflow listener.
The optional gateway retains its RPC allowlist, Rust ProtoJSON mapping and SSE
streams for future clients. Local development leaves it stopped. [Telemetry definitions](ayni/orchestrator/v1/telemetry.proto)

Before `ApprovePlan`, call `ValidatePlanVersion` with the workspace, project,
conversation, plan ID, expected version ID and content digest from `GetPlanVersion`.
Resolve any `approval_blockers` before a new approval. Each task also reports
its effective reviewed allowance and local `review_blockers`. A missing runtime
can block the run while the plan remains reviewable. The read grants no
permissions and performs no external checks. See [plan validation](../docs/technical/architecture/plan-review.md#validation-before-approval).

`ReviewTaskRun` previews the scoped repository, source commit, verified runtime
and limits. `StartReviewedTask` accepts the reviewed inputs and an idempotency
key. After execution and managed quality pass, `ReviewTaskPublication` previews
the destination and retained evidence for the attempt. For a revision, the
preview includes the original PR number and branch. After publication approval,
submit the returned request to `StartTaskPublication` and reuse that request and
key after a lost response. `GetTaskAttempt` returns the retained publication
result. [Task messages](ayni/orchestrator/v1/plans.proto)

## Repository planning

For an ordinary project conversation, leave the source fields on `SendMessage`
empty. To research a repository, pass its workspace catalog `repository_id`
and an optional short `branch` such as `main`. The catalog default applies
when omitted. For a revision, pass only `publication_id` from the same
conversation. The server derives the original PR branch and links the
proposed plan to the earlier plan. The `task/` branch namespace is reserved
for this flow.

Admission resolves the branch once and freezes the commit for queued turns
and retries. Reuse the same idempotency key and payload to recover a lost
response. A workspace repository grant and ready GitHub source connection
allow [bounded reads](../docs/technical/architecture/conversation-execution.md#bounded-tool-authority)
without a prepared runtime. This can send source excerpts to the configured
model and uses the project’s provider allowance.

Inspect `ListProviderCalls.repository_citations` for the turn. Match each
invocation to the tool name, repository, commit, path, inclusive line range
and result digest. Zero line numbers indicate a listing or a search without
a matching line. Model-authored references remain separate. Use `CreatePlan`
for an operator-authored fallback. Review and approve the draft, coding run
and any publication independently.

## Recovering a project from a generated client

1. Call `GetProjectExecutionSnapshot` with workspace and project IDs. Follow
   `next_page_token` until empty. Each page contains up to eight plan heads in
   ascending ID order. A changed project invalidates the continuation. On
   `HISTORY_SNAPSHOT_EXPIRED`, discard the partial view and restart at page one.
2. Use `GetPlanRun` to refresh one plan. An empty approval ID identifies a draft.
   Each approved plan retains the reviewed task order and shows the current
   attempt, its parent, selected upstream inputs, limits, confirmed token usage,
   outstanding questions and the separate stage outcomes. Read full evidence
   with `GetTaskAttempt`. An unobserved acceptance result carries no behavioral
   claim. The current publication gate still checks managed quality.
3. Resume `WatchConversation` at the returned conversation cursor. Re-read the
   plan after a relevant update or cursor expiry. Every read uses a consistent
   database snapshot. Neither an action hint nor a cursor grants permission.
4. For an interrupted reviewed start, resubmit `pending_reviewed_start` unchanged.
   For an uncertain publication, wait for the publisher to observe the forge.
   A recheckable revision conflict offers a separate reconciliation action.
   See `ErrorDetail.recovery_hint` for rejected commands. Reuse an existing
   idempotency key only with its original payload.

`GetRepositoryReadiness` reports local research, runtime, execution and publisher
eligibility for one catalog repository in the specified workspace and project.
Removing workspace availability revokes project associations. A replay of the
old association command returns its receipt without recreating that grant.
Source access, runtime identity and publication authority are checked again
on use. This observation does not probe GitHub or run repository code.
For catalog work, both publication review and new admission require a matching
publisher. Removing a grant also prevents the publisher from obtaining a new
push or PR creation permit. Previously issued receipts and reports survive.

Inspection and runtime preparation history use `limit` and `after_id`. Pass
`next_after_id` into the next request to continue in descending ID order.
`ListRuntimePreparations` also accepts `exclude_id` to omit the current
preparation from the history page.

## Generation and compatibility

All Orchestrator-owned interfaces remain v1 until alpha merges. Evolve this
canonical package and `ayni.orchestrator.events.v1` in place; do not introduce
parallel v2/v3 packages, event schemas or retained formats for new milestones.
Configuration revision IDs and executor generations identify immutable input or
ownership, not a protocol version. SQL migration ordinals and dependency pins
also retain their separate meaning. See the
[conversation execution contract](../docs/technical/architecture/conversation-execution.md)
for the consolidated policy and M2 boundaries.


Do not edit generated files. From the repository root:

```sh
buf format -w proto
buf generate
cargo xtask check protocol
cargo xtask check api
```

Rust descriptors are generated by `ayni-orchestrator-api`; TypeScript output lives in `clients/typescript/src/generated`. JavaScript 64-bit integers are decimal strings.

The PR workflow allows the one-time reset only when the base marker is the former baseline and the candidate marker is exactly `workflow-m1-private-v1`. Once established, routine changes run Buf FILE compatibility against the base contract. Changing the marker again requires a separately approved coordinated reset.

The `ayni.orchestrator.events.v1` workflow payloads define exact application-to-executor commands, signed executor claims/results, and targeted application decisions. Slice 2 moves those bounded canonical bytes through authenticated JetStream while PostgreSQL and the retained executor ledger preserve their respective authority and retry ownership.
