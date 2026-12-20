# Execution timeline

`ProjectConversationService.ListExecutionTimeline` exposes accepted transitions
to private-v1 clients alongside live activity. It is the retained-history boundary for
[observable execution](../../../ROADMAP.md#delivery-sequence).

## Retention and authority

PostgreSQL stores one immutable timeline entry per accepted conversation revision.
An insert trigger copies the activity, update kind and related resource identities
inside the transaction that writes a watch update. Rollback removes both records;
exact command/report retries use the existing deduplication boundaries. The runtime
can select and insert timeline rows but cannot update, delete or truncate them.
Readiness verifies the retention trigger and its definition in the catalog manifest.

Seven-day watch compaction does not remove timeline entries. Migration 28 seeds
history from existing paired activity/update rows; facts pruned before installation
are unavailable. `retained_from_revision` identifies the earliest available entry,
not a guarantee of complete history before installation. Timeline storage grows
with accepted transitions and must be included in database capacity and backup
planning. There is no automatic timeline retention deletion or audit export.

## Reading history

Every read validates workspace, project and conversation ownership. Pages are
newest first, default to 50 entries and permit at most 100. A zero snapshot revision
selects the current conversation revision in a repeatable-read transaction.
Continuation requests retain that boundary and use an exclusive `before_revision`.
New writes cannot shift or duplicate older pages. Future and overflowing bounds,
or a continuation without a snapshot boundary, are rejected. Timeline activity
cursors are empty and cannot resume a live watch.

Read history after the first authoritative snapshot. Keep historical pages frozen
while activity advances. Start a new boundary to refresh and discard late reads
after scope or boundary changes. On a read failure preserve the loaded history
and retry. The API carries turn and activity identities, related resources and
retained diagnostic trace IDs.
Conversation trace IDs come from the original admitted command receipt, survive
exact retry and queued FIFO promotion, and convey no authority. Older records
without retained context show no trace ID.

Accepted timestamps describe when the database recorded an observation. They do
not establish exact process or CPU time. Live progress, accepted turn timing and
task phase boundaries describe distinct events. For operational task review,
use the [developer CLI](../operations/developer-cli.md) to follow `status` and
`watch`, page through `steps` and inspect retained `evidence`. Task coding,
quality and publication remain separate outcomes. The conversation timeline
uses its own API and revision cursor.

## Provisional progress

`ListExecutionProgress` returns full bounded snapshots for active conversation
turns. It validates the complete parent scope and session generation. The isolated
worker retains a latest snapshot and at most 64 stage markers per command under
an independent 8 MiB preview quota. The supervisor forwards authenticated progress
using the existing session-authority boundary. PostgreSQL accepts monotonic
sequences for the exact active binding; changed exact retries and stale generations
cannot replace newer observations. New stage observations enter the accepted
timeline with safe round/call/tool identities; token fragments do not become
individual domain events.

Each preview is at most 16 KiB. Model requests, public assistant text and tool
activity are distinct observations. Reasoning, tool arguments and raw tool output
are excluded. Clients must reject stale responses by scope, request generation,
session generation and sequence. Fetch the full preview after reconnect.
Observation loss does not initiate a new model call. The accepted terminal message
replaces provisional output rather than appending a second transcript message.
Canonical terminal acceptance or cancellation deletes the database preview; worker
result acknowledgement clears its retained preview. Preview quota failures do not
abort or retry paid execution. Existing provider uncertainty and cancellation
contracts continue to govern possible remote effects and charges.

OpenAI Responses and Anthropic Messages streaming adapters parse bounded SSE,
including split UTF-8 and mixed line endings. They require a valid terminal result
before accepting provider evidence. Partial or malformed streams retain uncertainty
through the existing sending checkpoint. A partial preview never establishes usage,
success or a completed response. Scripted progress is identified as scripted and
never implies model invocation or provider token usage.

## Verification

The PostgreSQL gate exercises runtime-role inserts through the trigger, exact
command replay, stable pagination during new admission, restart, watch compaction,
scope and bounds rejection, forbidden deletion and disabled-trigger readiness.
Deployed qualification must also exercise PostgreSQL and JetStream together,
isolated-session progress, task timing and correlated traces. See
[observable execution acceptance](../operations/observable-execution-acceptance.md).
Future [Alpha 5](../../../ROADMAP.md#e-alpha-qualification) browser tests must
cover reload, cross-tab activity, refresh, scope isolation and recovery from
late or failed reads.
