# Execution tracing

Tracing explains execution across process boundaries. PostgreSQL receipts, accepted
activity and task evidence remain the authority for work and outcomes. Export is
optional. Collector failure, dropped spans or sampling cannot cancel accepted work,
authorize retries or replace project accounting.

## Retained execution diagnostics

Runtime stages, task coding, quality and publication, and conversation session
turns retain bounded outcomes in PostgreSQL. Runtime build checkpoints arrive
while the build runs. Supervisors also save Kubernetes lifecycle observations
before normal retirement, including exit codes, signals, restart counts and
known wait or termination reasons. A missing pod is recorded as `pod_lost`.
Certification records carry a closed cause, such as `signer_trust_mismatch` or
`protected_content_root_mismatch`, alongside the existing result code. Trusted code projects these records. The runtime image build also forwards
sanitized stdout and stderr from `ayni env build` through the exact build-stage
capability. Capture starts with the build command and preserves its final output
when earlier lines exceed the budget. The build child receives neither the stage
capability nor registry or signing credentials. Output may contain repository
or dependency details and is available through the private operator listener.

Each `build_output` record carries a stream, sequence, and text of up to 1 KiB.
Each stream keeps up to 48 live chunks and 16 final chunks per build attempt.
A final marker reports whether capture finished and whether lines or chunks were
omitted. A missing marker means capture did not finish. A stream that exceeded
its budget can be complete and truncated. The ordinary lifecycle records continue
to exclude raw container termination messages, credentials, and provider responses.

PostgreSQL retains these observations for 30 days. The control plane forwards
them after commit to the separate `ORCHESTRATOR_EXECUTION_DIAGNOSTICS_V1`
JetStream stream on `orchestrator.diagnostics.execution.v1`. The local stream
keeps up to seven days, 32 MiB or 50,000 messages and evicts old entries when a
limit is reached. Existing external brokers need the matching stream and a
publish grant for the application role. Delivery retries use a stable message
ID. Consumers can also deduplicate by execution identity and cursor. Broker
unavailability leaves the retained history and workflow admission available.

Operators can page or follow one execution on the private control-plane HTTP
listener using the corresponding supervisor authorization:

| Execution | Path | Query |
| --- | --- | --- |
| Runtime preparation | `/v1/runtime-supervisor/diagnostics` | `kind=runtime&id=<operation-id>` |
| Task | `/v1/session-diagnostics` | `kind=task&id=<attempt-id>` |
| Conversation session | `/v1/session-diagnostics` | `kind=session&id=<session-id>` |

`GET` returns up to 50 entries. Pass the last `cursor` as `after` to resume.
Append `/stream` to follow with Server-Sent Events. Reconnect after a stream
closes using `Last-Event-ID` or `after`. Streams are limited to 60 seconds per
connection. The operator listener uses the retained records for replay even
when the broker stream has evicted an entry. A workload that dies before it
reports can leave only its observed Kubernetes metadata and earlier checkpoints.

## Local collection

The optional OTLP collector is separate from the debug log collector.
For an authorized local release, use the Helm value
`ayni-orchestrator.observability.collector.enabled`. In the reusable chart
use `observability.collector.enabled`. The chart deploys the digest-pinned
OpenTelemetry Collector 0.147.0 with an internal `workflow-traces` Service and OTLP
HTTP on port 4318. The release's control plane, supervisors, session workers and
task/publisher processes receive the scoped exporter endpoint. Session/task egress
allows that same-release collector only. The collector has no external egress.
There is no public collector endpoint or proprietary observability requirement.

The collector rotates OTLP JSON files at 8 MiB with two backups and one-day age
retention, within a 32-MiB `emptyDir`. Its memory limiter and bounded batches keep
this a local diagnostic profile. Files disappear when the collector Pod is
replaced. Export evidence before that operation. Application and worker restarts
do not replace the collector. This is not a production trace retention service.

For an existing self-hosted collector, set `observability.tracesEndpoint` explicitly
in the reusable chart. The endpoint must be an HTTP(S) OTLP trace receiver without
embedded credentials, query parameters or fragments. Operators must configure the
appropriate private network-policy peers for an external collector. Enabling export
does not grant general worker network access. Leave both options unset to disable
export. Do not put prompts, provider credentials or repository content in exporter
configuration or attributes.

## Correlation and recovery

The API creates an admission span and freezes its validated W3C `traceparent` on
the command receipt. Immutable outbox bytes inherit that context when a turn is
eligible, including FIFO promotion after its predecessor finishes. Exact command
retries preserve the original context. Diagnostic metadata does not participate in
command identity or grant authority. Broker publication, supervisor receipt,
session storage/Pod preparation, worker execution and report acceptance continue the
same trace. Model and tool spans use the retained turn context and their call or
invocation identity. Library and provider details remain behind allowlisted spans.

Use `orchestrator status --json` and retained receipts to identify the
conversation and task attempt. The task attempt UUID, stripped of hyphens,
is its compact 32-hex trace ID. Correlate conversation spans by their
retained identifiers and trace context. Task source preparation, coding,
quality freeze and collection, application acceptance and draft publication
use that attempt trace. A confirmed recovery creates a new attempt trace
and links it to its explicit parent attempt. Spans are bounded. Redelivery,
retained-result replay and consumed-publication recovery use causal links. Ordinary polling and first publication are not
classified as replay. Outbox replay is identified using retained
publication-attempt counts. Broker redelivery uses the delivery count.

The credential-free managed-quality sandbox does not receive trace export
configuration. Trusted freeze/collection and acceptance operations bracket that
stage and correlate its retained outcome. Trace duration describes the measured
operation. Accepted activity timestamps describe recorded observations. Neither
should be substituted for an unrecorded exact worker-stage start.

Span attributes contain bounded workspace/project/conversation/turn/plan/task,
attempt, session/generation and provider/tool identities where applicable. They
exclude prompts, source, tool arguments/results and raw upstream errors. These IDs
stay in traces and scoped history, rather than metric labels. Existing static-name
queue, broker, scheduling, provider and recovery metrics remain operational signals.
Admission and provider/task/publication authority handlers additionally expose
fixed-name request/failure counters and duration histograms through `/metrics`.

## Inspect and verify

After an authorized execution, copy trace data from the collector's
read-only reader container to a new private directory. The current file
may cover only part of a journey after rotation.

```sh
umask 077
trace_dir="$(mktemp -d)"
kubectl --context docker-desktop -n ayni-orchestrator-live exec \
  deployment/workflow-traces -c reader -- cat /data/traces.jsonl > "$trace_dir/traces.jsonl"
cargo xtask evidence traces "$trace_dir/traces.jsonl" "$trace_dir/report" full
```

The [trace checker](../../../tools/xtask/src/evidence/traces.rs) reads the
local JSONL file. It rejects inputs larger than 32 MiB and content-bearing
attributes. It requires a new output directory and writes the allowlisted
`spans.json` projection and `outcome.json`. Inspect the reported gaps and
compare trace IDs with the relevant workflow receipts.

The final positional argument selects `conversation` or `full`. Both
require a single trace covering admission, broker delivery, session
preparation, scripted or model execution and report acceptance. The full
profile also requires a task trace spanning coding, quality and publication,
a linked replay of a repeated operation and cancellation reconciliation.
Scripted execution cannot establish model usage. Pair these diagnostics
with [retained attempt evidence](task-acceptance.md) and
[recovery receipts](recovery-acceptance.md) before drawing conclusions
about delivery or recovery.

## Sources

- [Collector file exporter configuration](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/v0.147.0/exporter/fileexporter/README.md)
  defines the pinned file format and rotation behavior.
- The repository's [execution timeline](../architecture/execution-timeline.md) owns
  retained history. [Operational acceptance](operational-acceptance.md) owns runtime
  qualification boundaries.
