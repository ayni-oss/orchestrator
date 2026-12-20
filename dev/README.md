# Development

Start the local backend from the Orchestrator checkout with `cargo xtask dev`
or `make dev`. The controller builds `target/debug/orchestrator` and owns
one `ayni-orchestrator-live` installation on Docker Desktop. Debug capture
and the pinned local runtime profile are enabled automatically.

In a second terminal in the same checkout, check readiness and use the CLI.

```sh
cargo xtask dev status
export PATH="$PWD/target/debug:$PATH"
orchestrator project list
```

Each command that needs the backend opens its own temporary loopback gRPC
forward. Contributors use Node.js and pnpm for the documentation site and server binding checks.

See [live development](LIVE.md) for connections and restarts, the
[development guide](../docs/technical/operations/local-development.md) for
prerequisites and migrations, and the [CLI guide](../docs/technical/operations/developer-cli.md)
for the first project and coding run.
