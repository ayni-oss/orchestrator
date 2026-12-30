# Use the developer CLI

The Rust CLI is the operator interface to the v1 gRPC services.
Start the [local deployment](local-development.md) with `cargo xtask dev`.
The controller installs `target/debug/orchestrator` when the backend is
ready. Import the [connections](local-development.md#import-credentials-at-installation)
you need. In a second terminal in the same checkout, run

```sh
cargo xtask dev status
export PATH="$PWD/target/debug:$PATH"
orchestrator project list
orchestrator project create ayni-oss
orchestrator project model
orchestrator repo connect ayni-oss/sandbox
orchestrator repo status
```

On a new installation, `project create` creates a matching workspace when
needed. Use `--workspace ID` to choose an existing workspace. The command
selects an existing project of the same name when the match is unique.
`--goal TEXT` only sets the goal of a newly created project. The catalog
command selects only the named repository from an authorized GitHub App
installation. Use `--connection ID` for multiple source connections.
Workspace access, project attachment and runtime preparation are separate.

With a terminal, omit the project name on `project use` to select from a list. A duplicate
name requires an ID. By default the client starts a temporary local port
forward to the Docker Desktop control plane for the duration of the command.
For a separate deployment, build a matching CLI with
`cargo build --locked --bin orchestrator`. Forward its trusted gRPC listener
to loopback and add `--endpoint http://127.0.0.1:PORT` and a separate
`--state PATH` to each command. The standalone Ayni executable is unnecessary here.

## Choose the project model

New projects start with the scripted provider. Importing an OpenAI connection
leaves this choice unchanged. `project model` reads the current project settings
and lists models discovered on enabled, validated OpenAI connections. Use the
exact model name and connection ID from that list. Choose a model that supports
the Responses API and function calling. Discovery alone cannot confirm those
capabilities. Enable `providers.openai.enabled` on the deployment before sending
model requests.

```sh
orchestrator project model MODEL --connection ID \
  --input-tokens 32768 --output-tokens 4096 --total-tokens 36864 --json
```

These example limits apply to future work in this project. The planner counts
tool definitions and file excerpts against its input budget. A coding task has
its own separately reviewed allowance. Omitting input or output limits keeps
their current values. Omitting the total keeps it or increases it to cover
their sum. The project instructions and idle timeout stay unchanged.

Review the project, connection, model and limits. Repeat the command with
`--approve DIGEST` using the returned approval digest. A changed project or
connection revision requires a fresh review. Saving settings sends no model
request. Run `project model` again to confirm the current revision. Use
`resume` after a lost reply to recover the original saved revision.

## Inspect and prepare a repository

Use an exact repository ID if a short name is ambiguous. Start with sandbox.
Use `--base alpha` for Orchestrator and `--base main` for Ayni. Keep the same
base throughout inspection, preparation and planning.

```sh
orchestrator repo status sandbox
orchestrator repo allow sandbox
orchestrator repo attach sandbox
orchestrator repo inspect sandbox --base main
orchestrator repo prepare sandbox --base main
orchestrator repo status sandbox
```

Skip authorization and attachment for repositories already available.
Inspect the commit, lock, signer trust and verified runtime. If a build is
needed, repeat preparation with `--build --seconds 1800`. Use `--registry ID`
and `--signer ID` to resolve ambiguous connections. A build may run repository
code and publish a signed runtime image. Review the exact destination and
allowance before confirming. Wait for verification and cleanup before coding.

A stable `0.18.x` lock can pass inspection even when its patch is absent from
the deployment. Preparation needs the exact installed release. The preview
shows its version, CLI digest, executor image and profile digest. If the
deployment changes those pins before admission, inspect the new preview
before approving again. See [runtime profiles](../architecture/runtime-preparation.md#selecting-an-exact-runtime).

### Upgrade an existing lock before preparation

If inspection reports an unsupported Ayni version, review a lock upgrade
before preparing a runtime. For example, with sandbox attached, run

```sh
orchestrator repo inspect sandbox --base main --json
orchestrator repo upgrade sandbox --base main --json
```

This step supports existing 0.17.1 Rust locks with mutation checks disabled
and unchanged inputs. It uses Ayni 0.18.0 to regenerate only `.ayni.lock`.
An already current lock needs no PR. Check the remaining findings separately.
Changes to tools, dependencies, trust, CI workflows or Ayni source pins need
their own review. For other upgrades, use Ayni's `env lock` workflow.

Check the base commit, old and new lock digests, destination and GitHub App
identity. If publication is blocked, check the installed App permissions
and [publication target](../../site/configuration.md#pull-request-publication).
After review, repeat the upgrade command with `--approve DIGEST` using the
exact digest from the preview. Orchestrator signs the change through the
installed App and opens a draft PR. GitHub may run repository workflows.
Use `resume` after a lost response. Inspect the new base after maintainer
merge, then review `repo prepare` separately. The upgrade itself starts
no model call, coding job or runtime build.

### Review a signing workflow for the published Ayni 0.18.0 builder

The release archives and the OCI manifests have separate signatures.
If you require a signed builder before preparing the first runtime, check
the manifest for the selected architecture. For the original 0.18.0 release
head, review a proposed manual signing workflow with

```sh
orchestrator repo inspect ayni --base main --json
orchestrator repo review-builder ayni --base main --json
```

The preview includes the exact new file, diff, SHA-256 digest, base, App
account and required grants. A read-only installation can inspect the proposal.
When the project lacks a matching publisher or the App lacks a required
grant, the CLI reports `publication_blocked` and returns no approval digest.
Keep that setting for preview-only access.

If authorized to publish, review the entire workflow and repeat the second
command with `--approve DIGEST` using the returned approval digest. This
opens a draft through the installed App. Existing PR checks may run.
Use `resume` after a lost reply. A changed base or different workflow
requires a new review. The command accepts no other workflow or release.

Merging the draft and dispatching the workflow on `main` are separate
maintainer decisions. Each dispatch checks the release, index and both
Linux images against the attested archives before issuing fresh keyless
signatures. The signatures endorse existing digests. They do not establish
how the original images were built. Check the run and independently verify
each public signature with Cosign before approving a runtime. For arm64 use

```sh
cosign verify \
  --certificate-identity https://github.com/ayni-oss/ayni/.github/workflows/sign-release-builder.yml@refs/heads/main \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  ghcr.io/ayni-oss/ayni-builder@sha256:8b774fce61de2fabf024400e8f0f52033ce6f65bb8a0871cb20a0b2e6c7e8b9e
```

Repeat for the index and amd64 digests in the reviewed workflow. If a
signature is missing or verification fails, stop and check the signing run.
Inspect the current heads again before reviewing `repo prepare`. This
release check is independent of the runtime certificate signer.

## Make and review a change

```sh
orchestrator request --repo sandbox --base main --file README.md \
  --criterion 'Example matches the public command' --seconds 1200 --tokens 10240 \
  'Add a short README usage example'
orchestrator plan review
orchestrator plan approve
orchestrator run
orchestrator watch
orchestrator diff
orchestrator quality
orchestrator diff --output change.patch
orchestrator evidence --output attempt.json
```

Repeat `--file` for each existing file. This creates a draft without calling
a model. Omitting files on a request previews a potentially paid planning
message. For a grounded plan, use a repository and branch without `--file`.

```sh
orchestrator request --repo orchestrator --base alpha \
  'Add offline help to workflow-diagnostic and test it'
orchestrator watch
orchestrator plan review
orchestrator plan checks --output review.json
```

Inspect the immutable source citations and model-proposed permissions. Review
each criterion against its executable check. Use `plan checks --grant review.json`
after editing to prepare a new draft based on that exact version. This works
on a single task. A newer version requires a fresh export. See the
[self-development guide](self-development.md) for executable examples.
Use `plan review` again to see the final draft before admission.
Plan approval admits the tasks. Execution approval separately authorizes
repository code and model usage. Inspect the commit, image, model and limits.
Choose `--task ID` for a plan with multiple tasks. Watch reads current
snapshots again after missed events. Interrupting it leaves the task running.
Use `status`, `watch --timeout 120` or `cancel` to inspect or stop the run.

Exports never overwrite files. Store them privately. Check the actual patch
and independent criteria. Inspect `steps` for model usage, checkpoint and
check results. Use `--attempt ID` to return to a previous candidate. An
authorized repair can use only the remaining time, tokens and rounds.
Plans without independent checks can still export patches. Live delivery
requires accepted evidence and an authorized App binding. Use
`orchestrator publish` to review the exact draft, then `watch`.
The submission receipt authorizes no further writes. Check the [task evidence](task-acceptance.md)
and confirm the PR identity and head on GitHub.

After a draft, use `orchestrator continue 'Clarify the example'` to start a
new reviewed plan on its existing head. Repeat plan review, approval,
execution and publication. Inspect human changes before proceeding. Check
the PR number and new head. The client never merges.

## Automate and recover

At an interactive approval prompt, review the inputs before typing `yes`.
Every command supports `--json`. A watch writes one JSON record per line.
An approval preview exits successfully with `approvalRequired` and an
`approvalDigest`. This indicates that the operation still needs approval.
After reviewing the entire preview, repeat the same command with
`--approve DIGEST`. A changed preview requires a new review. Inspect the
receipt on success. Never pipe unchecked digests directly into approvals.

| Exit code | Meaning |
| --- | --- |
| 0 | Read, preview or accepted command |
| 1 | File or malformed data error |
| 2 | Invalid input |
| 3 | Prerequisite, permission or allowance blocked |
| 4 | Conflict or stale review |
| 5 | Service failure or uncertain result |

Errors include `error.reason`, `error.recovery`, `error.message` and
`error.exit`. Choose exact IDs with `--workspace`, `--project`,
`--conversation`, `--plan`, `--task` and `--attempt`. Project status pages
accept `--page-token`. Use `--state PATH` for independent sessions. The default
is `$XDG_STATE_HOME/ayni-orchestrator/cli/session.json` with
`~/.local/state` as fallback. It can contain private objectives, answers and
pending requests. Keep it outside version control.

PostgreSQL owns the workflow. Use `pending` after an interrupted command and
`resume` to resend the exact retained request with its original key.
Inspect the server receipt before initiating a different operation. Use
`recovery list`, `recovery answer`, `recovery propose` and `recovery confirm`
for blocked coding attempts. Use `--help` for required arguments. Inspect an
uncertain provider result before acknowledging further spend. Use
`cancel --publication` to request cancellation of publication. A lost
publication response requires reconciliation before any further write.
