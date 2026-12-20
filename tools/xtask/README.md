# Rust project tooling

`cargo xtask` owns development, validation, generation and acceptance.

- `dev [status|stop|redeploy]` manages the singleton backend and builds the CLI.
- `check docs|docs-site|security|api|protocol|charts|tooling`.
- `generate protocol|schema [--write]|fixtures|contract-bundle OUTPUT`.
- `test unit|loopback|postgres [SUITE]|jetstream|durability`.
- `test deployment debug|recovery|topology` runs serial deployment checks.
- `evidence publication BASELINE CURRENT CREATES PULLS [IDENTITY]`.
- `evidence recovery DIRECTORY`, `manifest DIRECTORY [REPORT]`.
- `evidence traces INPUT_JSONL OUTPUT_DIRECTORY [conversation|full]`.
- `install helm|ayni`: checksum-verified Linux/amd64 CI bootstrap.

The standard-library-only bootstrap binaries in `tools/bootstrap` own image
build loops, PostgreSQL volume preparation and broker startup/provisioning.
They are also compiled directly with rustc during Docker bootstrap. PostgreSQL
role initialization is declarative SQL. No supporting Python, shell or
JavaScript implementation remains in these tooling paths.

Workload examples retain their own languages. The CLI uses the trusted
gRPC listener. Deployment checks read debug logs through the same API.
Evidence verifiers reject
changed artifacts, unsafe paths, missing replay and duplicate external effects.

See [local development](../../docs/technical/operations/local-development.md)
for the supported environment and validation commands, and the
[roadmap](../../ROADMAP.md#one-development-environment-and-rust-tooling) for scope.
