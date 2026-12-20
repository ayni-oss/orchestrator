# Durable plan review

The first M3 slice retains operator-authored plans in their originating conversation.
It implements review and revision from the [M3 contract](plans-and-approval.md).
[Structured agent proposals](agent-proposals.md) extend this review path; [approval and task admission](task-admission.md) bind explicit authorization to an exact reviewed version.

## Content and identity

`PlanContent` contains title, objective, included/excluded scope, constraints,
unresolved questions and ordered proposed task specifications.
Each task specifies a version-local key, objective, scope, acceptance criteria,
declared repository/source, execution limits and unresolved inputs.
Repository references are declarations, not verified evidence or execution permission.

| Record | Retained authority |
| --- | --- |
| Plan | Server-assigned ID, workspace, project, originating conversation, current version and optional same-conversation follow-up link. |
| Version | Server-assigned ID and ordinal, predecessor, immutable content bytes/digest, title, `local-operator` author and timestamp. |
| Write receipt | Conversation/method/key, exact request digest, command ID, version ID, conversation revision and resume cursor. |

Composite foreign keys bind the complete parent chain, predecessor and current
version to the same plan. The runtime can update only the current-version pointer;
it cannot update version content or delete plans, versions or receipts.
Task admission copies the immutable origin and exact version reference. Approved plans reject additional revisions.

## Canonical content and bounds

The persistence model serializes typed `PlanContent` using compact `serde_json`
with declaration-order fields, snake-case names and all fields present.
No maps or unknown fields are stored; strings and array order are preserved without
Unicode normalization. `content_digest` is `sha256:` plus lowercase SHA-256 of those exact bytes.

Request digests use the existing length-delimited request digest function over
method, owner IDs, plan ID, expected version, follow-up ID and canonical bytes.
The create-only fields are empty in revise commands; server-assigned IDs do not enter request content.

| Bound | Limit |
| --- | --- |
| Canonical stored version | 32,768 UTF-8 JSON bytes; reject rather than truncate. |
| Plans per conversation | 32, including follow-up plans. |
| Versions per plan | 64; exhausted capacity still permits exact receipt replay. |
| Proposed tasks per version | 32; an incomplete draft may have none. |
| Title | 1–256 UTF-8 bytes; nonblank and no surrounding whitespace. |
| Objective, scope, excluded scope | 4,096 UTF-8 bytes each; objective and included scope are nonblank. |
| Constraints, questions, acceptance criteria, unresolved inputs | At most 16 nonblank items per list; 2,048 UTF-8 bytes per item. |
| Task key | 1–64 ASCII letters, digits, underscore or hyphen; unique within a version. |
| Declared repository/source | 1,024/256 UTF-8 bytes; empty means unspecified. |
| Execution limits | Up to 2,048 UTF-8 bytes of descriptive constraints. The server never derives numeric budgets from prose. |
| Initial task allowance | Optional `allowance` with both `max_seconds` (1–3,600) and `max_tokens` (1–200,000). The pair is part of the reviewed content digest. Omitting it preserves existing plan bytes and [review defaults](task-execution.md#reviewed-repository-tasks). |
| Version-history page | Default 10, maximum 20 summary records; exclusive descending ordinal cursor. |
| List/snapshot | At most 32 plan heads; full content is fetched separately. |

All strings reject NUL. Accepted versions and receipts remain retained; there is
no deletion endpoint or automatic compaction. These per-conversation limits do
not establish overall production capacity, which remains M8 acceptance.

## Commands and observations

| Canonical v1 method | Behavior |
| --- | --- |
| `CreatePlan` | Owner scope, idempotency key, content and optional same-conversation `follows_plan_id`; returns initial version and receipt. |
| `RevisePlan` | Owner scope, key, plan ID, expected version ID and complete replacement content; returns appended version and receipt. |
| `GetPlanVersion` | Full owner scope and plan ID; empty version ID selects current content in one query. |
| `ValidatePlanVersion` | Check the exact current version and digest for approval blockers and local run prerequisites in one read-only snapshot. |
| `ListPlans` | Bounded current heads within one complete conversation scope. |
| `ListPlanVersions` | Immutable summary history within one plan; zero ordinal starts at newest, zero next cursor marks completion. |

Writes lock the owning conversation before checking receipts, capacity and the
expected head. They atomically retain the version, head pointer, receipt,
conversation revision, activity and `PLAN_VERSION_CREATED` watch update.
There is no broker command or coding dispatch.

Exact retries return the original version and receipt even after later revisions.
Changed content under the same key returns `IDEMPOTENCY_CONFLICT`.
Concurrent different-key edits serialize; a stale expected head returns
`ABORTED` with `PLAN_VERSION_CONFLICT` and changes nothing.

`GetConversationSnapshot` includes plan heads from its repeatable-read boundary.
Watch updates carry plan/version references without embedding content in activity.
Version history has independent immutable pagination; it is not inserted into
the chat transcript or another conversation's model context.

## Validation before approval

`ValidatePlanVersion` reads an operator draft or agent proposal under its full
workspace, project and conversation scope. Supply the plan ID, expected version
ID and content digest together. A stale version or mismatched digest requires a
fresh read. Validation leaves the conversation revision, watch cursor and task
set unchanged.

The response distinguishes two decisions.

- **Can the operator approve this version?** A plan needs at least one task,
  acceptance criteria for each task and no open scope questions. The report
  identifies tasks missing criteria. For an already approved plan, recover
  the receipt with `GetPlanApproval`. A fresh `ApprovePlan` checks the same
  scope rules again under the conversation lock.
- **What would block a reviewed run?** Each task reports its initial numeric
  allowance and any unresolved inputs, missing upstream selection, invalid
  branch or repository declaration, workspace access, project association,
  source availability or verified runtime requirement. Use the exact catalog
  URL ending in `.git` and a `refs/heads/` branch. A missing or ambiguous
  workspace match never reveals another workspace’s catalog entries.

Readiness can change while a version stays immutable. Validation reads only
local records. It never contacts GitHub, starts a build or executes repository
code. [Run review](task-execution.md#reviewed-repository-tasks) still checks
the current commit and lock. Dispatch separately checks the model connection
and execution authority. A dependent task still requires explicit upstream
selection through the trusted preparation path.

## CLI review and recovery

Use `plan review` for the current version, origin, digest, scope and tasks.
The private API provides history through `ListPlanVersions` and `GetPlanVersion`.
For a single-task plan, export a review file with `plan checks --output NEW_FILE`.
Review permissions and independent checks, then preview `plan checks --grant EDITED_FILE`.
A saved change appends a version. If the head has moved, review the new head
and export a fresh file before proposing more changes.

PostgreSQL owns accepted content. The [CLI session](../operations/developer-cli.md#automate-and-recover)
retains unresolved requests for exact-key retries through `pending` and `resume`.
Plan edits do not authorize paid calls, repository access or execution.
Review the resulting version again before `plan approve`.

## Validation

The cumulative PostgreSQL gate includes `tests/plans.rs`: restart/replay, scope,
concurrent edits, immutable history, transaction rollback, bounds and runtime grants.
The API/gateway integration covers the plan methods and typed conflicts.
CLI checks cover review, stale approval and check edits. Future browser qualification
also needs concurrent edits, draft preservation, escaping and recovery after response loss.

See [local development](../operations/local-development.md) for deployed checks
and [the delivery plan](../research/project-workflow-m3-delivery-plan.md) for later slices.
