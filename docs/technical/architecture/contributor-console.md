# Local operator access

The [developer CLI](../operations/developer-cli.md) is the operator interface.
Start or reuse the deployment with `cargo xtask dev` and check its owner and
readiness with `cargo xtask dev status`. Each CLI invocation can open a temporary
loopback forward to the control-plane Pod's gRPC listener. With an existing
forward, use `--endpoint http://127.0.0.1:PORT` for direct gRPC.
The [local controller](../operations/local-development.md) starts neither a
web application nor the optional API gateway.

## Task observation and publication controls

Use `status` or `watch` to follow the selected work and its linked attempts.
Inspect `steps`, `diff`, `quality` and `evidence` before making a decision.
Closing a watch leaves accepted work running. Use `cancel` to review an explicit
cancellation. `run` and `publish` have independent approvals. For publication,
check the accepted candidate, repository, branch, expected head and signing
identity. Use `watch` to check the retained commit and pull request receipt after publication.

Local selection and pending commands help resume a session. The server checks
scope and authority on every operation. After response loss, inspect `pending`
and use `resume` to replay the same request and key. For an uncertain external
write, check the retained attempt and wait for read-only reconciliation.

## Optional API gateway

Tools that require ProtoJSON or server-sent events can run
`workflow-gateway LISTEN UPSTREAM` separately. Use loopback IP addresses with
explicit ports for both sockets and point the upstream at a gRPC forward.
The adapter exposes allowlisted requests at `/api/{method}`, resumable observation
at `/watch` and protected [debug log routes](execution-capture.md). It serves
no application assets. Trusted server tools can also use the
[native TypeScript client](../../../clients/typescript/README.md) directly.

Canonical gRPC owns validation and authority. The adapter holds no credentials,
database connection, broker connection or workflow state. ProtoJSON represents
64-bit integers as decimal strings and preserves timestamp and enum conventions.

The gateway checks Host, Origin and fetch metadata, requires
`x-console-request: 1` for mutations, disables CORS and sends no-store responses.
Limits include 32 unary requests, eight watches and 64 KiB request bodies.
This trusted local boundary supplies no remote user authentication.

[Alpha 5](../../../ROADMAP.md#e-alpha-qualification) requires fresh browser
qualification when a frontend is implemented. Historical results cannot qualify
the current CLI, server or a future application.
