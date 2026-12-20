# Operational acceptance

Use the durable-handoff fixture before qualifying a deployed change.

```text
cargo xtask test durability
```

The Rust harness starts disposable JetStream and PostgreSQL fixtures.
It checks authenticated delivery, replay, ledger ownership and broker
capacity. Preserve the test results and revision. It does not use a
maintainer's deployment or live provider credentials.

## Deployed evidence

Check `cargo xtask dev status` before running the [direct gRPC log
checks](debug-capture-qualification.md). Run each profile serially.
`cargo xtask test deployment topology` also requires retained conversation,
task and publisher fixtures. See the [validation prerequisites](local-development.md#validation).
Missing workload fixtures leave isolation unqualified.

For an authorized CLI run, record the checkout, deployment image digests,
task and attempt IDs, [receipts](task-acceptance.md#retain-one-attempt),
observed cancellations and [recovery outcomes](recovery-acceptance.md).
Preserve identity across retries. State which workload, failure and
capacity scenarios were exercised. Docker Desktop NetworkPolicy enforcement
remains unqualified.

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/operational-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
