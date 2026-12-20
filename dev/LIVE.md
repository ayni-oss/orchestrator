# Live development

Run `cargo xtask dev status` before starting work. A single checkout owns the
Docker Desktop environment. Start the backend with `cargo xtask dev` or
`make dev` and keep that terminal open. An empty cluster gets a fresh release.
Existing installations retain their database, broker and execution history.

To import connections at startup, use
`cargo xtask dev --env-file dev/.env --name 'Local development'`.
For an existing deployment, use `cargo xtask dev import` with the same
options. Keep the ignored file private. The importer requires `grpcurl`.
See [credential groups and retry behavior](../docs/technical/operations/local-development.md#import-credentials-at-installation).

In a second terminal in the owning checkout, wait for `cargo xtask dev status`
to report `ready`, then run `target/debug/orchestrator project list`. The
CLI opens a temporary gRPC forward through `kubectl`. Check the
[CLI guide](../docs/technical/operations/developer-cli.md) for access and approvals.

The controller rebuilds affected backend components. After correcting a
failure, run `cargo xtask dev redeploy`. Before switching checkouts or
restarting a changed controller, run `cargo xtask dev stop`. Restart from
the intended checkout. See [local development](../docs/technical/operations/local-development.md)
for migration safeguards and Docker Desktop's unqualified NetworkPolicy boundary.
