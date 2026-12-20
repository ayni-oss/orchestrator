# Cumulative recovery acceptance

Test durable handoff and task fencing separately.

```text
cargo xtask test durability
cargo xtask test postgres task_runs
```

For log collector restart, run `cargo xtask test deployment recovery` on
the [single deployment](local-development.md). This profile covers
[debug capture](debug-capture-qualification.md#canonical-checks). Workflow
continuation requires separate evidence.

## Recover a CLI operation

After a lost response, inspect `orchestrator pending` and the server's
retained state. `orchestrator resume` retries the saved request with the
original key. Compare the returned receipt and exact IDs before starting
different work. Reconcile any uncertain external write first.

For a blocked coding attempt, inspect `orchestrator recovery list`. Use
`recovery answer` or `recovery propose` with the scoped IDs and additional
limits. Review the parent, saved patch and possible provider charge before
`recovery confirm`. Record the confirmation receipt, linked attempt and
[separate parent and child evidence](task-acceptance.md#retain-one-attempt).
A changed proposal needs fresh review.

## Verify a retained fixture bundle

`cargo xtask evidence recovery DIRECTORY` consumes a complete
[recovery fixture bundle](../../../tools/xtask/src/evidence/recovery.rs)
with queued cancellation, active cancellation, pod loss and replay records.
It creates `acceptance.json` once. Verify the manifest with
`cargo xtask evidence manifest DIRECTORY acceptance.json`. A single CLI
attempt export has a different schema. Retain the report's explicit
qualification limits and unmet prerequisites.

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/recovery-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
