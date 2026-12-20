# Durable workflow operations

Use the [developer CLI](developer-cli.md) for workflow operations and the
trusted [v1 services](../../../proto/README.md) for administrative calls.
This runbook covers the PostgreSQL control plane, authenticated JetStream
profile, retained supervisors and isolated workloads. It grants no
production deployment, credential or migration authority.

## Startup sequence

1. Preserve existing PostgreSQL, JetStream and supervisor volumes. On the local profile, distinguish a [new cluster from a retained installation](local-development.md) before provisioning.
2. The migration init container reads the migrator URL, takes a transaction-scoped advisory lock, validates retained history and checksums, applies [pending migrations](../../../backend/servers/control-plane/crates/workflow-postgres/migrations/README.md), installs runtime grants and validates the catalog manifest.
3. NATS requires authenticated identities. The local provisioning hook configures the command, report, decision and diagnostics streams and the durable consumers.
4. The control plane validates the runtime database role, binds its HTTP and trusted gRPC listeners and resumes pending outbox and report acceptance.
5. The conversation supervisor validates its retained executor identity, binds the pre-provisioned command and targeted-decision consumers, reconciles acknowledged decisions and resumes retained work. Task workers receive scoped attempt authority through the task supervisor.

Broker unavailability does not make PostgreSQL readiness false. Both broker
clients retry without discarding retained owner state.

## Probes and checks

`/healthz` reports process liveness without consulting dependencies. `/readyz` validates PostgreSQL migration version, checksums, catalog manifest, and exact runtime privileges. Database failure returns HTTP 503 without exposing a credential or raw diagnostic. A full or unsupported-version report quarantine also returns a named readiness failure. `/metrics` reports durable queue/outbox/quarantine pressure and process timing/counters using safe identities.

Check the local controller and trusted API from the owning checkout.

```sh
cargo xtask dev status
target/debug/orchestrator project list --json
```

An empty inventory can be a valid response. Check specific workflows
through [attempt receipts](task-acceptance.md#retain-one-attempt).
The [deployed debug check](debug-capture-qualification.md) qualifies
capture separately. Verify migrations, broker capacity, named consumers
and ledger ownership against their own checks before claiming broader
[operational acceptance](operational-acceptance.md).

## Configuration and session recovery

Read `orchestrator project model --json` before changing provider settings.
The current configuration pointer can advance. Each revision and admitted
turn input stays immutable. `UpdateAgentConfiguration` uses an expected
revision and scoped idempotency key. Read the current revision again
after a stale edit. For a lost response, inspect `orchestrator pending`
before using `orchestrator resume` to replay the original request.
`GetTurnInputs` and `GetTurnContextInputs` expose bounded frozen input evidence.
Admission reserves the 10,000-reference context limit conservatively, including
possible predecessor responses. Capacity is rejected before message admission.

`ListConversationSessions` lists retained generations for one conversation.
`ReplaceConversationSession` requires the expected generation and original
idempotency key. The listing's advisory `can_replace` flag becomes true only
for an idle or expired generation with no active work or unresolved outbox
handoff. The mutation rechecks that condition under the conversation lock
before fencing it.

The next eligible turn advances the generation. Active work recovers through
its existing authority ledger. Replacing a generation does not retry prior work.

Session result ledgers and their scoped credentials join the retained-state
boundary. Preserve them with PostgreSQL, JetStream and the supervisor ledger.
A session worker has no database credential, broker credential or Kubernetes API
token. The trusted supervisor alone provisions session workloads. Provider
credentials are mounted directly only into explicitly enabled, workspace-scoped
OpenAI or Anthropic sessions.

The dedicated session namespace is `<workflow-namespace>-sessions`, labelled
with its parent namespace and retained by Helm. Each generation has an immutable
bearer Secret and its own 512 MiB PVC. The supervisor has get/create/delete Pod
rights and get/create Secret/PVC rights only in that namespace. Workers have no
Kubernetes API token. The NetworkPolicy declares supervisor-only ingress and no arbitrary
worker egress except the explicitly configured provider path. Verify cluster
network enforcement separately.

Worker ledgers retain exact requests and results until the application decision
handoff. Resolved entries release request contents and retain digest/result
tombstones for eight days. Execution prunes expired resolved tombstones and
fails closed at 50,000 rows or 256 MiB active retained bytes. Idle exit requires
no unacknowledged result or unresolved provider reservation. Restart adopts the same
generation's PVC. A turn after expiry or replacement receives a new
generation and separate PVC.

## Provider and tool recovery

The session ledger retains each provider exchange and bounded tool invocation.
A sending exchange without retained response evidence is uncertain and cannot be
resent automatically. A retained final response replays its exact result through
the existing signed report and application decision.

Use `AcknowledgeProviderUncertainty` only after reviewing the exact call ID,
request digest and possible charge. The command requires a scoped idempotency
key and an explicit possible-charge acknowledgement. Once the accepted uncertainty
report and outbox handoffs settle, one transaction records the receipt, closes the
held turn, retires its generation and promotes queued work.

Acknowledgement preserves the old ledger and uncertain call evidence. Unknown
usage and its reservation remain unknown and charged. It neither reconciles a
provider result nor retries the uncertain request. Keep the retired generation's
PVC for operator investigation.

Tool failures use safe reason codes. Review the read bound or admitted budget
before submitting new work. Changing instructions cannot increase permissions. Activity exposes tool identifiers and digests, never arguments,
outputs or reasoning.

## Schema and stream changes

Every forward migration requires a monotonically increasing installation ordinal, stable checksum, transaction-safe DDL, advisory-lock concurrency evidence, explicit runtime grants, an updated manifest checksum, and malformed-schema/privilege failure tests. Never edit an applied migration.

All owned interfaces and retained formats stay v1 until alpha merges. SQL
migration ordinals continue to advance within that contract.

The broker profile retains the M1 bounds. A reviewed change must preserve independent command/report/decision capacity, `discard=new`, oldest-record survival, seven-day age, denied delete/purge, the server/PVC headroom calculation, and least-subject ACLs. Provision consumers before new producers.

## Credentials and roles

The reusable chart's [base installation](../../site/installation.md#prepare-the-cluster-and-services)
uses five distinct immutable Secrets for the migrator PostgreSQL URL,
runtime PostgreSQL URL, application NATS password, executor identity and
signing seed, and session authority token. Optional debug collection,
runtime preparation and publication have separate authority settings.

The local chart also owns NATS administrative and acceptance-harness
identities. Keep the database administrator credential with PostgreSQL.
Import [external service connections](local-development.md#import-credentials-at-installation)
via the trusted loopback service. Keep secrets out of ConfigMaps, command
arguments, logs, events, reports and broker payloads.

Rotate immutable credentials with new Secret names and an ordered workload rollout. Do not retire the executor credential, key, consumer, or ledger while a targeted decision is unresolved. Local development never resets retained data automatically. Do not patch an immutable Secret in place.

## Backup and restore

The session namespace has Helm keep policy. `cargo xtask dev stop` scales
down the application controllers before removing their execution pods.
Workflow and session PVCs and immutable Secrets remain in place. There
is no automatic purge command. Deleting retained namespaces or storage
requires a separately authorized, ownership-verified operator action.

A consistent backup quiesces admission and preserves PostgreSQL, JetStream,
the supervisor ledger and every unresolved session ledger with its scoped
credentials. PostgreSQL alone is insufficient during an unresolved handoff.
Restore only matching migration, checksum and protocol revisions. Start
stateful dependencies first, then the control plane and retained executor.
Check `cargo xtask dev status` before admitting new work.

SQLite workflow files from the superseded implementation are not backups. The executor ledger is a separate current protocol store and must not be imported into PostgreSQL.

## Failure handling

| Signal | Interpretation | Action |
| --- | --- | --- |
| `/healthz` fails | Process or Pod unavailable | Inspect Pod status and safe redacted logs |
| `/readyz` fails | PostgreSQL connection, role, migration, checksum, or schema failure | Repair the database boundary. Never bypass validation |
| Outbox remains `pending`/`stored` | Broker unavailable/full or no accepted owner | Restore broker/executor. Preserve exact PostgreSQL bytes |
| Turn remains `processing` | Accepted retained executor has not produced an accepted terminal report | Restore that executor and its ledger. The broker does not reassign an accepted owner |
| Executor transport retries | Stream/consumer/ACL unavailable | Repair the pre-provisioned broker profile. Do not grant admin rights to the workload |
| `IDEMPOTENCY_CONFLICT` | Scoped command key reused with changed bytes | Reconcile the caller and retain the original receipt |
| `RESOURCE_EXHAUSTED` | FIFO or retained-capacity bound reached | Restore capacity without deleting accepted owner state |
| `HISTORY_SNAPSHOT_EXPIRED` | Stable pagination boundary expired | Fetch a fresh snapshot and restart pagination |
| `WATCH_CURSOR_EXPIRED` | Cursor predates the seven-day replay watermark | Resume without a cursor to receive an authoritative snapshot |
| Watch `RESOURCE_EXHAUSTED` | Reader exhausted its bounded delivery buffer | Reconnect with the last consumed cursor |
| `workflow_report_quarantine_full` | Report quarantine reached a count or byte limit | Restore compatible consumption. Keep producing-side exact bytes |
| `workflow_report_quarantine_unsupported_version` | Retained report requires a newer consumer | Upgrade the consumer before the producer and allow exact-byte replay |
| Future schema version | Binary older than retained state | Deploy a compatible newer binary. Never downgrade against retained stores |

Keep application logs limited to stable IDs and safe reason codes.
Keep credentials, exact command and report bytes, signatures and raw
database diagnostics out of logs. Treat retained workload output as
private and potentially sensitive.

## Rollback boundary

Check the retained schema, protocol revisions and outstanding handoffs
before changing binaries. Repair forward after admission. Preserve
PostgreSQL, broker state, decisions, ledgers and unresolved publication
receipts. A failed migration requires diagnosis before another rollout.
Do not reset a retained installation to recover from a schema mismatch.
