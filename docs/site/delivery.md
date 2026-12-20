# Change requests and pull requests

Use the CLI to request one change in one repository. Review the plan,
the actual coding run and any GitHub write separately. The project keeps
the plan, attempts, checks and PR identity.

## Project request and coding run

[Choose a project model](projects.md#choose-a-model) and
[attach the repository](repositories.md#use-it-from-a-project).
Planning can proceed while the runtime is being prepared.

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    request["Request a scoped change or authorize planning"] --> plan["Review files, checks and allowance"]
    plan -->|Approve exact version| runtime{"Verified runtime matches source lock?"}
    runtime -->|No| prepare["Review runtime preparation"]
    prepare --> runtime
    runtime -->|Yes| review["Review commit, image, model and limits"]
    review -->|Approve execution| run["Worker creates a patch and runs checks"]
    run --> eligible{"Quality and acceptance criteria pass?"}
    eligible -->|No| repair{"Repair authorized and within allowance?"}
    repair -->|Yes| run
    repair -->|No| evidence["Inspect evidence and resolve the blocker"]
    eligible -->|Yes| publish(["Review patch and publication separately"])
```

For an interactive approval, inspect the preview before typing `yes`.
With `--json`, an approval preview exits successfully and returns
`approvalRequired` and `approvalDigest`. To proceed, repeat the action
with `--approve DIGEST` using the digest from the reviewed preview. Check
the receipt. If the preview changes, review it again. Never pass an
unchecked digest directly into an approval.

## Request a change

Choose the request style that fits your task.

- Repeat `--file` for each existing file in a scoped draft. This records
  the plan without calling a model.
- Omit `--file` to preview paid planning against the selected repository
  and branch. Approval can send source excerpts to the model. Follow with
  `orchestrator watch` and inspect the proposed plan and source citations.

For a small Rust exercise, start with a repository where the binary is
`math-validation` and the requested command and test file are absent.
The example uses project ceilings of 32,768 input and 8,192 output tokens.
Its time and token allowance is shared across at most two attempts.

```sh
orchestrator request --repo sandbox --base main --file src/main.rs \
  --seconds 1200 --tokens 81920 \
  --criterion 'Round up a remainder' --criterion 'Preserve exact division' \
  --criterion 'Support zero numerator' --criterion 'Avoid overflow' \
  --criterion 'Reject zero denominator' \
  'Add ceil-div <u64> <u64> and a new integration test in tests/ceil_div.rs'
orchestrator plan checks --output review.json
```

Keep the exported plan, version and task IDs. Replace only the
`engineering` object in `review.json` with the one below. Leave
`judgment_ids` empty. Each criterion needs one independent check or a
named human judgment. Build and test commands provide additional evidence.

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
```

Check the objective, repository, branch, read and write permissions,
commands, expected results and allowance. The edit creates a new version
of a single-task draft. A stale version requires a fresh export. Keep
credentials out of selected files. Dependency manifests, locks and quality
policy are protected from edits.

Keep a Rust task small. The worker accepts up to 64 selected and newly
created paths together, 128 KiB of input text and 16 writable paths.
Each response can supply 32 KiB of file contents in total. The cumulative
patch can reach 60 KiB. A task allows up to 16 behavior checks and eight
rounds. A lower project or task limit still applies.

## Review the coding run

```sh
orchestrator plan approve
orchestrator run
```

Plan approval admits the task. Use `--task ID` if necessary to select one.
Before approving execution, check the exact commit, immutable runtime
digest, model, input reservation, output space and cost limits. Execution
can run repository code and spend tokens. Changed inputs require fresh
review. A changed lock may need a [new runtime](repositories.md#prepare-a-runtime).

```sh
orchestrator watch
orchestrator status
orchestrator steps
orchestrator diff
orchestrator quality
orchestrator diff --output candidate.patch
orchestrator evidence --output attempt.json
```

A worker can repair a failed check within the remaining rounds, time and
tokens. Inspect the new attempt and use `--attempt ID` to revisit an older
one. Check the actual patch, managed quality, command results, case IDs,
exit codes and output digests. Exports never overwrite existing files.
Store patches and evidence privately.

If the plan includes a human judgment, review the exact candidate first.
Use its digest and the pending criterion ID. Record the reason for
`--verdict approve` or `--verdict reject`.

```sh
orchestrator decide --candidate DIGEST --criterion ID --verdict approve --reason TEXT
```

Publishing requires a nonempty patch, passing managed quality and accepted
independent evidence for the current candidate. A task without independent checks can
still export its patch.

## Interruptions and recovery

Stopping `watch` leaves the task running. Use `orchestrator cancel` to
review cancellation or add `--publication` to target publication.
After a lost response, inspect `orchestrator pending`. Use
`orchestrator resume` to retry the retained request with its original key.
For a blocked coding attempt, use `orchestrator recovery list`. Check
`orchestrator --help` for answering questions, proposing a continuation
and confirming its allowance. Investigate uncertain model usage before
authorizing further spend.

## Pull request creation and iteration

The publisher operates on the repository and base branch in the publication
review. A new task produces a draft PR. A linked follow-up updates the same
PR after its own plan review, coding run and publication review.

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    review["Review checked patch, repository and base branch"] -->|Publication approved| draft["Push task branch and open a draft PR"]
    draft --> confirm["Record confirmed PR number and head"]
    confirm --> next{"Follow-up on open PR?"}
    next -->|No| human(["Maintainer reviews and decides whether to merge"])
    next -->|Yes| follow["Create a linked plan on the PR branch"]
    follow --> repeat["Approve plan and coding run for the revision"]
    repeat -->|New candidate accepted| revision["Review patch and approve update to this PR"]
    revision --> match{"PR still open at reviewed head?"}
    match -->|No| blocked["Block update and report PR conflict"]
    match -->|Yes| update["Push to the same branch and verify the new head"]
    update --> reviewed(["Same PR ready for another review"])
```

## Publish a draft pull request

Check the [authorized destination](configuration.md#pull-request-publication)
and GitHub App permissions, then run `orchestrator publish`. Review the
repository, base and proposed branch, exact patch, title, description,
bot identity and sign-off before authorizing a write. The publisher checks
the signature, identity, sign-off, source commit and file tree. A failed
check blocks publication.

The receipt acknowledges the request. Use `orchestrator watch` and verify
the draft URL, number and head commit on GitHub.

## Revise an open pull request

Select the published task and start a linked request on its existing head.

```sh
orchestrator continue 'Clarify the command usage and test the error message'
```

This example previews paid planning. Repeat plan review, execution,
acceptance and publication review for the revision. The publisher checks
the PR identity, open state and reviewed head. A changed head blocks the
write. Review any human edits before proceeding.

If publication is interrupted, inspect the original attempt and reconcile
the branch and PR before another write. Confirm a successful update by
checking that the PR number stayed the same and its head advanced.
The maintainer decides when to merge.
