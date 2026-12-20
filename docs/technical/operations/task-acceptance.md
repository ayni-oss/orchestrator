# Isolated task delivery acceptance

Run the database suites and [offline worker examples](self-development.md#reproduce-the-offline-worker-tests)
for the relevant implementation boundaries.

```text
cargo xtask test postgres task_execution
cargo xtask test postgres task_runs
cargo xtask test postgres publications
```

These cover preparation without dispatch, frozen inputs, concurrent runs,
cancellation, retained quality, independent acceptance and publication
authority. The offline fixtures use deterministic responses. Verify real
effects separately on the [single installation](local-development.md).

## Retain one attempt

Use the [developer CLI](developer-cli.md) to review the plan and run.
Retain approved inputs and command receipts, including the selected task
and attempt IDs. In the same session, substitute the actual attempt ID.
Use fresh, private output paths for each candidate.

```sh
orchestrator status --json
orchestrator steps --attempt ATTEMPT_ID --json
orchestrator diff --attempt ATTEMPT_ID --output candidate.patch --json
orchestrator quality --attempt ATTEMPT_ID --output quality.json --json
orchestrator evidence --attempt ATTEMPT_ID --output evidence.json --json
```

An unavailable patch or quality artifact blocks its individual export.
The evidence report contains `task`, `attempt`, `acceptance` and
`publicationReceipt`. Verify scope, reviewed source commit, runtime image,
patch and quality digests, behavior results and any human judgments.
Retain the parent and child separately after a repair. Protect exports
as private source data.

## Confirm delivery

An accepted candidate still needs a reviewed publication destination and
explicit approval. Check the publication request receipt, wait for the
terminal result and export a fresh evidence file. Confirm
`publicationReceipt.signatureVerified`, verified bot identity, sign-off,
commit and tree against the [publication contract](../architecture/task-publication.md#observation-and-validation).
Verify the URL, draft number and head on GitHub. For a revision, record
both heads and the unchanged PR number. Reconcile an uncertain result
before any further write. Fixture counters and local exports alone cannot
establish live delivery.

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/task-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
