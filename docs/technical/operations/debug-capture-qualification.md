# Debug capture qualification

Use the [single Docker Desktop deployment](local-development.md). Start it
with `cargo xtask dev` and check `cargo xtask dev status` for the owning
checkout and `ready` phase. The development profile enables debug capture.
The [capture contract](../architecture/execution-capture.md) defines source
identity and coverage. Keep captured bytes private.

## Canonical checks

With Rust, kubectl and `grpcurl` available, run one check at a time.

```text
cargo xtask test deployment debug
cargo xtask test deployment recovery
```

The [deployment harness](../../../tools/xtask/src/testing/deployment.rs)
holds the acceptance lock, forwards a temporary loopback port to the control
plane and calls `DebugLogsService/GetDebugCapabilities`. It creates named
fixture pods in the existing environment and removes them after the check.

- `debug` checks regular, init, sidecar and failed-start inventory, exclusion
  of an unrelated pod, repeated lines, control characters and binary bytes.
  It compares retained bytes before and after deleting the source pod. The
  [reader](../../../tools/xtask/src/testing/logs.rs) limits each fixture
  download to 1 MiB and keeps the raw bytes in memory.
- `recovery` verifies crash-loop restart inventory, a Kubernetes OOM
  termination and forced-deletion uncertainty. It deliberately deletes the
  `log-collector-0` pod, waits for its StatefulSet to recover with the
  existing PVC and checks that the original source IDs are still present.
  API-only capture cannot claim complete coverage of the crashing pod.

These tests use direct gRPC. No application session or external provider
credentials are needed. Neither check resets PostgreSQL, JetStream or the
collector journal.

## Inspect a source

For a manual capability check, open a short-lived forward in a separate
terminal. Bind the trusted control plane only to loopback. Stop the forward
when done.

```sh
kubectl --context docker-desktop -n ayni-orchestrator-live port-forward \
  --address 127.0.0.1 deployment/control-plane 15051:50051
```

In the inspection terminal, run

```sh
grpcurl -plaintext -d '{}' 127.0.0.1:15051 \
  ayni.orchestrator.v1.DebugLogsService/GetDebugCapabilities
```

Use the [v1 debug service](../../../proto/ayni/orchestrator/v1/telemetry.proto)
for authorized source inspection. Prefer the narrowest execution and source
filters. Treat all output as untrusted and sensitive. Avoid replaying raw
control sequences into a terminal or attaching raw records to a PR.

1. Call `ListLogSources` with `executionId`. Pass `nextAfterId` as
   `afterId` until the continuation is empty. Check the pod, container,
   restart count and capture status before choosing its source ID.
2. Call `ReadLogs` with `sourceId` and `after`. Use the first
   `highWaterCursor` as the snapshot boundary. Advance to `nextCursor`
   even when filtering leaves an empty page. If the cursor has expired,
   record a gap. Keep ProtoJSON 64-bit cursors as decimal strings.
3. For live inspection, pass the same filters inside `query` to
   `WatchLogs`. Resume from the last consumed page and account for gaps.
   Use [CLI attempt evidence](task-acceptance.md) for workflow results.

## Collector backlog regression

The telemetry sender previously resubmitted pending batches every 250 ms on the
same healthy stream. When commits were slower, queued duplicates delayed fresh
records. The sender now keeps one bounded window of at most 32 records, refills it
after committed acknowledgements, and replays unacknowledged records only after
reconnection. A stalled connection is retried after 30 seconds without progress.

The slow-acknowledgement regression commits 96 records with a 25 ms delay per
acknowledgement. The former sender issued 373 requests without draining within
10 seconds. The corrected sender issues exactly 96 and drains in about 2.6 seconds.
The lost-acknowledgement replay regression continues to preserve exact records.

The control plane also opened and authenticated a PostgreSQL connection for each
record. Under local resource limits, live metrics showed commits averaging about
250 ms. History pages also authenticated separately, causing downloads of the
retained backlog to exceed the existing 15-second timeout. Separate dedicated
connections now serve log reads and writes from a store and its clones. Workflow
connections remain separate. The PostgreSQL regression verifies reuse, terminates
both connections independently, and confirms reconnection and idempotent replay.

## Singleton qualification, 11 November 2026

Both checks passed on that revision after the fixes. At the time, the debug
check also exercised the former web client's history, follow and pause
controls. The recovery check restarted the collector and passed crash-loop,
OOM and forced-deletion coverage in the same deployment. These observations
predate the direct gRPC harness and cannot qualify a new revision.

The preserved collector journal started with 6,070 pending records (4,341,486
serialized bytes) and drained to zero after rollout, remaining at zero after the
collector restart. Its cumulative durable
acknowledgements advanced without a journal reset or retained-data deletion.
PostgreSQL, JetStream, supervisor ledger and collector PVC identities were
unchanged. A retained-source download that exceeded 15 seconds before reader
connection reuse completed in about 2.1 seconds afterward.

Pinned workspace Clippy and tests, the PostgreSQL replay/reconnection tests,
the retired client's checks, protocol generation checks, Helm validation,
security/tooling checks and document validation passed. Managed Ayni quality
completed with all four signals passing against the pinned image and lock.
These results retain the qualification limits below.

## Remaining qualification boundary

These fixtures do not establish complete four-slice acceptance or coverage of
every real workload. Qualify real runtime/task/verification/publication paths,
nested-container cleanup, cancellation and abandoned-spool recovery,
worker/control-plane outages, rotation, eviction and storage exhaustion. Preserve
verifier parsing/isolation and stale-generation rejection while doing so.

Kubernetes API collection cannot guarantee complete output across rotation,
rapid restarts or abrupt deletion. Docker Desktop remains unqualified for
NetworkPolicy enforcement. Neither a passing fixture nor the enabled local
development runtime profile changes those limits.

Earlier dedicated-environment evidence and retired launcher names remain in Git
history. They are not commands or qualification claims for the singleton setup.
