# Contributing

Contributions are submitted through pull requests. Keep changes focused, add
appropriate tests, and ensure the required checks pass.

## Pull requests

Start each change on a fresh descriptive branch from the latest `origin/alpha`
and target the PR at `alpha` explicitly, even while the default branch is `main`.
Do not work directly on either integration branch or reuse a merged branch.

[ROADMAP.md](ROADMAP.md) owns planned direction and milestone scope. Each PR is
its own work item: link the relevant roadmap section and describe prerequisites,
observable outcomes, acceptance criteria, failure/recovery cases, and validation
results. A separate GitHub issue or issue-closing keyword is not required; do not
create duplicate issues for roadmap work. Update the roadmap when direction or
milestone status changes. Optional GitHub milestones can group related PRs;
reuse a matching milestone or create one for an agreed roadmap milestone when useful.

Use a Conventional Commit pull-request title:
`<type>(<optional-scope>)<optional-!>: <description>`. The title becomes the
squash-merge commit. CI rejects titles outside the supported `build`, `chore`,
`ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`, `style`, and `test`
types.

Trusted metadata automation classifies the pull request for GitHub Projects:

- `feat` and `perf` use `kind/feature`;
- `fix` uses `kind/bug`;
- `docs` or a `docs` scope uses `kind/documentation`;
- a `security` scope uses `kind/security`; and
- all other supported types use `kind/chore`.

Classification does not assign priority. The automation owns those five
`kind/*` labels on pull requests and reapplies the classification when a title
changes.

## Alpha product delivery

Use the [alpha product contract](docs/technical/architecture/alpha-product.md) for
workspace/project scope, engineering autonomy, environment changes, task graphs
and plan-selected PR layout. The [roadmap](ROADMAP.md#delivery-sequence) sequences
usable increments; a backend-only implementation does not complete a product slice.
Keep the CLI as the product interface and preserve the v1 services for future
clients. Delivery stops at reviewable PRs. Never merge automatically.

## Alpha contracts

All Orchestrator-owned interfaces remain v1 until alpha merges. Extend the
canonical API, event, schema and retained format contracts in place rather than
adding parallel versions. Regenerate bindings and update consumers in the same
PR. Immutable configuration revision IDs, ordering revisions, executor/session
generations and SQL migration ordinals still advance: they identify data and
installation steps, not another interface. Exact dependency versions remain
pinned. See the [conversation execution contract](docs/technical/architecture/conversation-execution.md)
for the consolidated M2 decisions and retained-state rules.

## Developer Certificate of Origin

Every commit, including maintainer commits, must carry a valid DCO sign-off:

```bash
git commit -s
```

Configure cryptographic commit signing and use `git commit -S -s` when making
signed contributions. The DCO sign-off and a cryptographic signature serve
different purposes; both are required for protected branches.

## Local validation

Use the pinned toolchain in `rust-toolchain.toml`:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets
cargo xtask test loopback
cargo check --workspace --all-targets
pnpm install --frozen-lockfile
pnpm typecheck
pnpm test
pnpm proto:check
pnpm chart:check
pnpm docs:check
cargo xtask test postgres
cargo xtask check api
```

Run `cargo xtask dev` to build the CLI and reconcile the local backend.
Exercise the affected v1 operations, failures and recovery through the CLI.
Node.js and pnpm support the server binding checks and documentation site.
Future client work follows [backend qualification](ROADMAP.md#backend-qualification-gate).

Run affected protocol, Helm and repository quality checks described by
`.github/workflows/pr-validation.yml` and `.ayni.toml`. Runtime behavior changes
also require the explicit Docker Desktop Kubernetes topology.

Tests that bind real TCP fixtures declare a loopback prerequisite with an
explicit ignore reason and a `_requires_loopback` suffix. The local host loopback
gate checks socket capability, reconciles the declared source inventory
with Cargo's ignored-test inventory, and executes every listed fixture. It fails
when networking is unavailable or an inventory differs. Run it locally for affected
networking behavior. PostgreSQL, JetStream and deployment acceptance also run locally.

## Shared CI

CI consumes the public composite actions from `ayni-oss/ayni/.github/actions/`,
pinned to an immutable source revision with a `shared CI` comment. They provide
locked Node installs, public project file checks, title classification, managed
Ayni execution and PR quality feedback. Metadata and report jobs do not check out
PR code; only those jobs receive write permissions. Protocol, Helm and security
checks remain specific to this repository.

PR CI runs ordinary Rust tests once through the managed Ayni quality contract in
`.ayni.toml`. The separate Rust job checks formatting, Clippy, tooling boundaries
and the Rust tooling and bootstrap tests. The API job checks protocol
compatibility and the server bindings. Documentation checks include a site build.

PR CI omits the PostgreSQL, JetStream, loopback and deployment acceptance
suites. Passing CI alone cannot establish end-to-end product acceptance.
Reintroducing automated acceptance requires a separate decision about
scope and runtime.

## Documentation

Use [the documentation index](docs/index.md) to find current guides.
[Documentation authoring](docs/technical/contributing/documentation.md) describes the
source layout, link checks and publication workflow. Planned direction belongs in
the roadmap; individual delivery status and evidence belong in pull requests.
