# Use the developer CLI

The Rust client uses the same v1 workflow service as the local application.
Install the [local deployment](local-development.md), import connections and
create a workspace and project first. Set the project model, input and output
limits in settings. From the Orchestrator checkout run

```sh
cargo build --locked --bin orchestrator
export PATH="$PWD/target/debug:$PATH"
orchestrator project list
orchestrator project use ayni-oss
orchestrator repo status
```

With a terminal, omit the project name to select from a list. A duplicate
name requires an ID. By default the client starts a temporary local port
forward to the Docker Desktop service. For an existing local gRPC listener
add `--endpoint http://127.0.0.1:PORT` to each command. The web gateway port
is a different service. The standalone Ayni executable is unnecessary here.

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
Patch export alone cannot qualify signed delivery.

After a draft, use `orchestrator continue 'Clarify the example'` to start a
new reviewed plan on its existing head. Repeat plan review, approval,
execution and publication. Inspect human changes before proceeding. Check
the PR number and new head. The client never merges.

## Automate and recover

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
