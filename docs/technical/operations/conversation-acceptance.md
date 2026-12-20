# Conversation acceptance

Use the Rust suites to check local transport and retained conversation
state before testing a deployed conversation.

```text
cargo xtask test loopback
cargo xtask test postgres sessions
cargo xtask test postgres provider_calls
```

The loopback suite checks its local listener and executes the ignored tests
declared for loopback networking. The database suites use disposable fixtures.
They exercise frozen turn inputs, session expiry, replacement, stale reports,
cancellation, reserved usage and uncertain outcomes.

## Deployed evidence

Check the owner and readiness of the [local deployment](local-development.md).
Use [`orchestrator project model`](developer-cli.md#choose-the-project-model)
to confirm the connection, model and limits. A `request` without `--file`
requires separate authorization for potentially paid planning. Review the
repository, branch and possible source disclosure before approving it.

Retain the command receipt, conversation and turn IDs, selected configuration
revision, terminal result and proposed plan if present. Follow with
`orchestrator watch --json` and re-read `orchestrator status --json`.
Check actual provider call evidence before claiming live model coverage.
For unknown outcomes, follow [provider recovery](operations.md#provider-and-tool-recovery).

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/conversation-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
