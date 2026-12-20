# Observable execution acceptance

Run the retained-history tests with disposable PostgreSQL, then use the
[direct gRPC capture checks](debug-capture-qualification.md) against the
[local deployment](local-development.md).

```text
cargo xtask test postgres execution_timeline
cargo xtask test postgres watch_feasibility
cargo xtask test postgres logs
cargo xtask test deployment debug
```

The deployment check requires `grpcurl` and debug capture. It compares
raw bytes for a scoped source before and after fixture deletion. The separate
`cargo xtask test deployment recovery` check restarts the log collector.
Coordinate these tests serially with other users of the deployment.

## Correlate a real attempt

Use `orchestrator watch --json` for progress, then compare
`orchestrator status --json` and `orchestrator steps --attempt ID --json`
with the [attempt evidence](task-acceptance.md#retain-one-attempt). Save
receipts and stable IDs across interruptions. Identify any missing or
expired observations explicitly. Raw log completeness cannot be inferred
from an accepted task.

Use [execution tracing](execution-tracing.md#inspect-and-verify) only when
OTLP collection is enabled. Correlate the supplied trace file with the
actual conversation and task IDs. A trace describes observed activity.
The retained workflow receipts establish accepted transitions.

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/observable-execution-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
