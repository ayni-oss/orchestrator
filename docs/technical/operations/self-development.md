# Verify a change to Ayni or Orchestrator

First [qualify both coding runtimes](runtime-onboarding-test.md) for the selected release.
Use the [developer CLI](developer-cli.md) with an attached repository, inspected commit and verified runtime. Start with the small Rust example. Each reviewed task fixes the files, allowance and checks before the coding model runs. [Plan and evidence contracts](../../../proto/ayni/orchestrator/v1/plans.proto) also support clients using gRPC directly.

## Review a Rust change

Use [`orchestrator project model`](developer-cli.md#choose-the-project-model) to select a ready OpenAI connection before reviewing an engineering run. The trusted dispatcher uses its retained credential revision for coding and repairs. Workspace secrets cannot authorize these runs. For the example below, review a project input ceiling of 32,768 and an output ceiling of 8,192 tokens. The default 8,192 input limit is too small for the inspected source plus the request. The task allowance applies across all rounds and does not increase either project ceiling.

For an isolated deterministic run, keep the project's scripted configuration, enable the local `taskExecution.fixtureEnabled` setting and use the exact objective `Task ceil-div verification fixture` in the same request below. Keep the same files, criteria and checks. This path requires execution approval and runs repository code. It uses no paid provider. Disable the fixture before switching to a real model and record the real outcome separately.

```sh
orchestrator request --repo sandbox --base main --file src/main.rs \
  --seconds 1200 --tokens 81920 \
  --criterion 'Round up a remainder' --criterion 'Preserve exact division' \
  --criterion 'Support zero numerator' --criterion 'Avoid overflow' \
  --criterion 'Reject zero denominator' \
  'Add ceil-div <u64> <u64> and a new integration test in tests/ceil_div.rs'
orchestrator plan checks --output review.json
```

Keep the exported plan, version and task IDs. In `review.json`, replace `engineering` with the following object. Keep `judgment_ids` empty for this example. The number of criteria must equal the number of checks plus human judgments. Command results are additional evidence.

```json
{
  "read": ["src/main.rs"],
  "edit": ["src/main.rs"],
  "create": ["tests/ceil_div.rs"],
  "delete": [],
  "commands": ["cargo-build", "cargo-test"],
  "maxRounds": 2,
  "checks": [
    {"id":"round","bin":"math-validation","args":["ceil-div","7","3"],"expectSuccess":true,"expectedStdout":"3\n"},
    {"id":"exact","bin":"math-validation","args":["ceil-div","6","3"],"expectSuccess":true,"expectedStdout":"2\n"},
    {"id":"zero","bin":"math-validation","args":["ceil-div","0","5"],"expectSuccess":true,"expectedStdout":"0\n"},
    {"id":"maximum","bin":"math-validation","args":["ceil-div","18446744073709551615","2"],"expectSuccess":true,"expectedStdout":"9223372036854775808\n"},
    {"id":"reject-zero","bin":"math-validation","args":["ceil-div","1","0"],"expectSuccess":false,"expectedStdout":""}
  ]
}
```

```sh
orchestrator plan checks --grant review.json
orchestrator plan review
orchestrator plan approve
orchestrator run
```

Review each preview before repeating its command with `--approve DIGEST`. Execution may spend model tokens and run repository code. Inspect the exact commit, image, model limits and first-call reservation. Allow room for complete replacement files on output and a larger input on repair. A failed check can trigger a linked attempt after cleanup, with the saved patch and remaining allowance. Missing usage or an uncertain call prevents automatic repair. Inspect each attempt separately.

```sh
orchestrator watch
orchestrator steps --attempt ATTEMPT_ID
orchestrator quality --attempt ATTEMPT_ID
orchestrator diff --attempt ATTEMPT_ID --output candidate.patch
orchestrator evidence --attempt ATTEMPT_ID --output candidate.json
```

Check the managed result, command and check IDs, exit codes, stdout digests and any pending judgments. Use `decide --candidate DIGEST --criterion ID --verdict approve --reason TEXT` only for a named human criterion after review. Acceptance requires a nonempty patch, passing managed quality, every approved check passing and every pending judgment approved. Record the candidate and acceptance digests.

Review `orchestrator publish` separately. [Signed App delivery](../architecture/task-publication.md) requires an authorized repository destination and verified bot identity. Confirm the draft URL, head, signature and sign-off on GitHub after publication. If the route is unavailable, export the patch and evidence. An export alone does not establish delivery.

## Choose a verifier profile

The verifier compiles offline with a locked Cargo graph, a fresh target directory, sealed source and no provider, registry or publication credentials. Build steps are implicit for behavior checks. `cargo-build` records the targeted build. `cargo-test` additionally runs the ordinary suite. The [worker profiles](../../../backend/workers/conversation-supervisor/src/task_worker/verifier_profiles.rs) pass argument vectors directly. The coding request excludes profile inputs and expected answers. Avoid duplicating hidden cases in the objective.

Coding grants cannot change dependency manifests, lock files, protected policies or other inputs named in the managed lock. Approved reads may include manifests. Credential filenames are excluded from coding context. Review each selected source for embedded secrets before authorizing a model call.

| Check `bin` | `args` | Passing observation |
| --- | --- | --- |
| Cargo binary name | Literal arguments | Exact UTF-8 stdout including final newline, and the reviewed success or rejection. Setup failures, signals, Rust panics and incomplete or oversized captures cannot satisfy rejection. |
| `cargo-test-exact` | Package, `lib` or `test:NAME` or `bin:NAME`, fully qualified test name | Successful exit, one passing test and the exact named result. Set `expectedStdout` to `test FULL_NAME ... ok\n`. Zero matches and ignored tests fail. |
| `rust-harness` | Package, public crate name, complete Rust source, optional arguments | The checked source lives outside the editable checkout. The verifier compiles it against the package's public library and compares the program's stdout and status. Review the harness as executable code. |

For Ayni, request a regression test named `language::tests::parses_node_aliases` in `core/src/language.rs`. Check it with `["ayni-core","lib","language::tests::parses_node_aliases"]`. Independently use `rust-harness` with package `ayni-core`, crate `ayni_core`, this source as the third string, no additional arguments and successful stdout `node\nnode\nnode\nnode\nunsupported\n`.

```rust
fn main() {
    for input in ["node", " NodeJS ", "JavaScript", "TYPESCRIPT", "unknown"] {
        match input.parse::<ayni_core::Language>() {
            Ok(language) => println!("{language}"),
            Err(_) => println!("unsupported"),
        }
    }
}
```

For Orchestrator, request help before any endpoint connection. Check `workflow-diagnostic` with `["--help"]`, successful exit and `usage: workflow-diagnostic [--endpoint URL]\n`. Add an exact test under package `ayni-orchestrator-control-plane`, target `bin:workflow-diagnostic`. Network isolation blocks server access. Review the code for early return before connection setup.

## Qualification of inspected commits

These measurements describe the older 0.17.1 inputs. Repeat them for the new release.

The local App successfully inspected both commits and sandbox main at
`c22fb79400b95fa0664b08a7c4d84cce2660f6ab` using the developer CLI. Both
target locks reproduced byte for byte with Ayni 0.17.1 in clean exports.
Use mise 2026.6.14 for Ayni and 2026.10.25 for Orchestrator. The pack sizes
below use a local depth-one Git upload-pack request. Remote compression,
runtime readiness and live artifact sizes remain unverified.

| Measurement | Ayni main | Orchestrator alpha |
| --- | --- | --- |
| Commit | `b82574c78c3725bbcad854cf5a992580b0293c78` | `f080473df4d9dbe1efd7dc4eaddbc320783ca671` |
| Exact editable file | `core/src/language.rs`, 1,825 bytes | `backend/servers/control-plane/src/bin/workflow-diagnostic.rs`, 10,730 bytes |
| Encoded files plus 1,024-byte reserve, before tools and instructions | 3,179 bytes | 12,680 bytes |
| Tracked files and observed Git pack | 430 files, 873,120 bytes | 787 files, 1,721,736 bytes |
| Lock bytes and locked Rust toolchain | 5,231 bytes, Rust 1.97.1 | 8,243 bytes, Rust 1.94.0 |
| Public trust pairs, abbreviated | `project-2026=503e6585…` | `project-2026=503e6585…`, `ayni-oss=aa5c009e…` |

Both trees have a single locked Rust root, no submodules or symlinks, and matching contract and dependency-input digests. Both locks specify Ayni 0.17.1, Linux arm64 and amd64, four CPUs, 8,192 MiB, 2,048 processes, 8,192 file descriptors and no Docker or network access. The sandbox public entry `ayni-oss=503e6585…` at `c22fb794` matched the enabled local signer. Neither target accepted that exact pair during inspection. Compare the full public key and ID before preparation. Follow the [signer setup procedure](../../site/repositories.md#set-up-a-signer) for missing trust.

Each file fits the selection limits of 64 files and 128 KiB, and the 32 KiB combined replacement limit per round. Whole-tree context exceeds both selection limits. An 8,192-token input ceiling is already too small for the Orchestrator example under the conservative encoded-byte reservation. Check preflight on the actual plan. The Git pack limit is 8 MiB and the cumulative patch limit is 60 KiB. Validate the complete managed report on a real worker against 512 KiB stdout, 8 KiB stderr and 2 MiB serialized quality evidence. Tree size cannot establish those results.

## Reproduce the offline worker tests

```sh
cargo test --locked --offline -p ayni-orchestrator-conversation-supervisor \
  --bin ayni-task-worker verified_rounds
```

The [synthetic fixtures](../../../backend/workers/conversation-supervisor/src/task_worker/verified_rounds.rs) compiled a dependency-free crate twice from a local Git pack. The truncating candidate passed its own integration test but failed rounding and maximum-value checks. The repaired patch passed all five cases, including exit 1 and empty stdout for division by zero. A separate public-library fixture passed the external harness and the named test. Missing and ignored tests were rejected despite Cargo exit 0. These tests use scripted responses and local compilers. They do not establish live model execution, managed Ayni quality, deployed isolation or delivery of either project.
