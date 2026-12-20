# Server-side TypeScript gRPC bindings

This private package contains generated native gRPC bindings for `ayni.orchestrator.v1`. It is a contract artifact for trusted server-side tooling and must not be imported into browser bundles.

The protobuf sources under `proto/` are canonical. Do not edit `src/generated`; run `buf generate` from the repository root. The package entrypoint re-exports the generated `ayni.orchestrator.v1` index. Protobuf 64-bit integers use decimal strings to preserve exact values in JavaScript.

The control plane exposes the trusted v1 listener inside its pod. The Rust CLI uses its own generated client and temporary loopback forwarding. Run `pnpm typecheck` and `pnpm test` from the repository root to check the server-side TypeScript contract and shared wire fixtures. External distribution requires a separate contract and security decision.
