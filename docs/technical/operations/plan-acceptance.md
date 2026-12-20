# Plans and approval acceptance

Run these checks against disposable PostgreSQL fixtures.

```text
cargo xtask test postgres plans
cargo xtask test postgres plan_proposals
cargo xtask test postgres plan_approval
```

The suites exercise scoped immutable versions, retry and revision races,
proposal provenance, stale or cancelled proposals, approval atomicity and
retained task origin. Approval alone never dispatches repository code.

## Deployed evidence

Use the [CLI](developer-cli.md#make-and-review-a-change) to create a scoped
draft with `request --file PATH` or to authorize a provider planning request.
For the latter, retain the source citations and frozen commit alongside
the provider result. Use `plan checks --output review.json` for a single
task. Review permissions, executable checks, judgment IDs and cumulative
limits before revising the draft with `plan checks --grant review.json`.

Save the final `orchestrator plan review --json` response and check approval
blockers separately from execution blockers. After an authorized
`plan approve`, retain the approval receipt, version and content digest,
conversation and admitted task IDs. Verify they match the reviewed draft.
A changed version needs a new review. See [task acceptance](task-acceptance.md)
for execution and publication.

## Historical evidence

The [earlier milestone protocol and results](https://github.com/ayni-oss/orchestrator/blob/9de06f53/docs/technical/operations/plan-acceptance.md)
apply to that revision and its retired acceptance harness. Qualify new
changes with current fixtures and retained CLI evidence.
