# Ayni 0.18 runtime onboarding test

This is the first [Alpha 1 self-development](../../../ROADMAP.md#alpha-1-self-development)
test after the CLI cutover. Can a maintainer select the existing project and
obtain two verified development runtimes from the terminal? Keep model calls,
coding tasks and PR publication outside this test.

## Starting evidence

On 20 December 2026, the CLI inspected these heads with the installed GitHub
App. Both were already available to the workspace and attached to the project.
Source research was ready. Both build previews stopped before approval because
no enabled signer matched a trusted key ID and public key. No runtime was built.

| Target | Inspected commit | Lock | Execution |
| --- | --- | --- | --- |
| Orchestrator `alpha` | [670188e3](https://github.com/ayni-oss/orchestrator/commit/670188e383785da67aad17380f8f10c938135307) | 0.17.1 | Verified runtime required |
| Ayni `main` | [ef578674](https://github.com/ayni-oss/ayni/commit/ef578674f18b45b7d7dfc4e20386df5537fce8bd) | 0.17.1 | Verified runtime required |

The sandbox also reported 0.17.1 and trusted its enabled signer. Use it as
the small regression case. Only the two target repositories require verified coding runtimes.
Recheck every head and release when resuming.

## 1. Establish the release

At inspection, [the improvements](https://github.com/ayni-oss/ayni/pull/135)
had landed on `main`, [release PR #136](https://github.com/ayni-oss/ayni/pull/136)
reported conflicts, and [0.17.1](https://github.com/ayni-oss/ayni/releases/tag/ayni-v0.17.1)
was the latest published release.

```sh
gh release list --repo ayni-oss/ayni --limit 10
gh pr view 136 --repo ayni-oss/ayni --json state,mergeable,mergeStateStatus
gh release view --repo ayni-oss/ayni --json tagName,isDraft,isPrerelease,assets,url
```

Check the exact stable 0.18 patch required by each lock. If unpublished, diagnose the Release
Please conflict and lock refresh in Ayni. Keep release metadata under its
normal automation and leave merges to the maintainer. Prepare compatibility
work in parallel. Block final pins and runtime builds until release validation
passes. Never label an unreleased checkout or a 0.17.1 image as 0.18.

For each patch, record the exact tag and source commit, verified Linux amd64 and arm64 archive
checksums, extracted arm64 CLI checksum and signed arm64 builder manifest
digest. Check the CLI version, lock format and worker contract together.
Select [exact runtime profiles](../architecture/runtime-preparation.md#selecting-an-exact-runtime) for the patches being exercised.
Keep these inputs fixed for the test.

## 2. Upgrade the projects together

Use separate linked PRs where changes are needed. Start each branch from
the latest integration commit. Keep Ayni independently useful.

| Project | Work and check |
| --- | --- |
| Ayni `main` | Verify Release Please updated the workspace version, Cargo lock and managed lock together. Exercise the checkout CLI via `cargo run --locked -p ayni-cli --`. Check the published artifacts against the tagged source. |
| Orchestrator `alpha` | Check the [default runtime and library pins](../../../tools/xtask/ayni-tool.json). Verify all six library dependencies and `Cargo.lock` against the pinned source. Exercise the exact selected patch and reject mixed lock, certificate, CLI and evidence versions. Preserve retained operations. |
| Sandbox `main` | Verify the lock with its exact CLI. Run its independent arithmetic baseline and managed checks. Keep this a small control before larger Rust workloads. |

When their inputs change, regenerate the affected root locks and the Orchestrator locks under
`dev/fixtures/{runtime-preparation,task-quality}/source`. Use each lock’s exact CLI,
each repository’s pinned tools and its existing immutable provisioning base.
The inspected locks record mise 2026.6.14 for Ayni and 2026.10.25 for
Orchestrator and the sandbox. Check those values again after release.
Run `ayni env lock` twice, compare the bytes and run `ayni env lock --check`.
Regenerate the deterministic task pack with `cargo xtask generate fixtures`.
Review changes to the lock, supported platforms, resource limits and tools.
Keep quality policy and public trust intact unless separately reviewed.

Verify compilation on the pinned Rust toolchains and in the worker images.
Check the shared CI action pins separately from the CLI release. Run the
[repository checks](local-development.md#validation) and matching managed
checks. Confirm offline preparation, report parsing and artifact limits on
the actual worker. Record blockers separately for each repository.

## 3. Check access on the merged heads

Use one [local deployment](local-development.md). Check its owner and free
space on the host, Docker and Kubernetes node before a build or retry.
Reconcile the upgraded controller, worker, verifier and executor. Wait for
`ready` and compare their identities with the reviewed inputs. Run Docker
Desktop workloads serially. NetworkPolicy enforcement remains unqualified.

```sh
cargo xtask dev status
export PATH="$PWD/target/debug:$PATH"
orchestrator pending
orchestrator project list
orchestrator project use ayni-oss
orchestrator repo status
orchestrator repo inspect sandbox --base main --json
orchestrator repo inspect orchestrator --base alpha --json
orchestrator repo inspect ayni --base main --json
```

Reuse the existing connections and memberships. If missing, follow
[connect, allow and attach](../../site/repositories.md#connect-source-access).
Check exact branch SHA, source connection revision, selected release, policy
and lock digests, fingerprint, signer trust and inspection findings. Only
`adapter_discovery_pending` and `runtime_verification_pending` may remain.

Both inspected targets trusted the same public key as `project-2026`.
The enabled signer used a different ID. Recheck the full key and ID against
each merged policy. If the key matches, use the reviewed
[additional signer procedure](local-development.md#import-credentials-at-installation)
and select its UUID with `--signer`. Keep the original signer. Otherwise
review a trust change in the affected repository and regenerate its lock.
Never substitute a key based on its name. Reinspect after changes.

## 4. Prepare one repository at a time

Start with Orchestrator. Finish verification and cleanup or record the
blocker and confirm no work is active before continuing with Ayni.

```sh
repo=orchestrator
base=alpha
orchestrator repo status "$repo" --json
orchestrator repo prepare "$repo" --base "$base" --json
```

For Ayni, change both variables and use the same review procedure.

```sh
repo=ayni
base=main
orchestrator repo status "$repo" --json
orchestrator repo prepare "$repo" --base "$base" --json
```

The preview grants no authority. Confirm the commit, lock, registry,
repository-specific GHCR destination, signer, platform, executor digest,
time limit and build allowance. Use explicit registry and signer IDs if
needed. Check that the GHCR package matches the repository and the tag
includes the architecture and exact lock fingerprint. Even reuse runs
repository code and requires approval. Repeat the
exact reviewed command with `--approve DIGEST` only after authorization.

For a missing image, request a separate preview for one build, certification
and publication. Review the allowance against observed Rust storage and time
needs. The example uses 1,800 seconds.

```sh
orchestrator repo prepare "$repo" --base "$base" --build --seconds 1800 --json
```

Repeat the approved build command with its own `--approve DIGEST`.
After approval, follow the run with `orchestrator repo status "$repo" --json`.
Record whether an image was built or reused. A verified cache hit demonstrates
reuse only. Leave existing images intact. On a lost response check `pending`
and `resume` the same request. Reconcile an uncertain push by reading the
registry before retrying. Stop on stale inputs, invalid signatures, denied
access, TLS errors, exhausted storage or incomplete cleanup. Retain the run ID,
failed stage, safe reason and next action. Reinspect a changed head.

## 5. Decide whether coding can start

Keep one record per target with the release, commit, inspection, lock and
policy digests, approved inputs, run and preparation IDs, platform, build
count, registry readback by immutable digest, elapsed time, peak storage,
verification results and manual interventions. Keep credentials and raw
private evidence out of the PR. Mark each target built, reused or blocked.

Require all of the following from the CLI for each target.

- `runtime.preparation.state` is `ready`. Its commit and lock digest match
  the reviewed inputs and `image_digest` matches the registry readback.
- `content_verified`, `managed_compatible` and `cleanup_complete` are true.
- `readiness.selected_preparation_id` matches the verified preparation ID.
  Workspace access and project association remain true and execution is
  `REPOSITORY_READINESS_STATE_READY`.
- Open a fresh CLI session with a separate `--state` file, select the same
  project and confirm both status reads return the same verified identities
  without starting another build.

Report development readiness separately from fresh build coverage. Once both
are ready, continue with the [independent repair and coding tests](self-development.md).
Those require separate approvals and actual task evidence. The remaining
[Alpha 1 gates and later milestones](../../../ROADMAP.md#delivery-sequence)
still apply.
