# Task draft publication

> Legacy command examples below describe historical qualification. Use the
> [single-environment guide](../operations/local-development.md) for current commands.

## Planned alpha publication

The [alpha delivery contract](alpha-product.md#task-graphs-and-pr-structure) lets
the reviewed plan group several modular tasks into one repository PR or choose
separate/stacked PRs. Execution/publication grants may be approved with the plan;
authoritative publication and uncertain-effect recovery remain distinct. The
one-task/one-draft flow below is current behavior, not that full PR-group contract.
Alpha stops at reviewable PRs and never merges or deploys.

## Current publication contract

> UI status: the local product supports configuration and basic workspace/project
> navigation; see [integration connections](../architecture/integration-connections.md).
> Conversation/task browser steps below describe the retired UI and remain
> historical. Their acceptance profiles require replacement coverage. The API
> gateway itself serves no UI assets.

An operator can publish one exact completed task as a GitHub draft pull request.
Publication requires accepted changes and passing managed quality evidence.
Coding, quality and publication retain separate outcomes; publication never
reruns coding or merges a pull request.

## Operator authority

`ReviewTaskPublication` supplies the exact start request, destination, checked
patch and quality digests, commit message and PR description. Review the
bot’s DCO sign-off and approved content before sending that request unchanged.
`expected_publication_digest` covers the full stable command, including the
App identity and repository binding. The server assigns the write deadline.
Changed evidence requires a new review. Replaying a retained idempotency key
with the same inputs returns its receipt, including older acknowledgements
without this digest. A new App publication always requires the digest.

The control plane and publisher share an explicit allowlist of up to 16
[targets](../../site/configuration.md#pull-request-publication). A target binds
one workspace and catalog repository to a canonical public GitHub HTTPS
clone URL and an expected bot login and numeric user ID. Duplicate routes
within a workspace are invalid. Workspace availability, project association,
the current catalog identity and the installation’s scope still apply.
Control-plane access uses a dedicated authority capability and fenced Pod
identity. A task cannot choose a token, owner, API host or signing key.

## Durable external actions

```mermaid
---
config:
  theme: neutral
  look: classic
  layout: elk
---
flowchart TD
  reviewed["Approved publication"] --> tree["Apply checked patch to frozen source"]
  tree --> sign["Spend one signing permit and ask GitHub to create objects"]
  sign --> verify{"Verified bot, sign-off, parent and tree?"}
  verify -->|No| stop["Block before any ref update"]
  verify -->|Yes| receipt["Retain commit, tree and verified identity"]
  receipt --> branch["Spend write permit and push with exact Git lease"]
  branch -->|Revision| observe["Verify same open PR at signed head"]
  branch -->|New branch| draft["Look up prior PR and create a draft at most once"]
  branch -->|Response lost| recover["Reconcile by reads only"]
  draft -->|Response lost| recover
  recover -->|Exact PR match| retained["Retain result"]
  draft -->|Confirmed| retained
  observe -->|Confirmed| retained
```

PostgreSQL retains the immutable command, ownership generation, ninety-second
lease, ten-minute write deadline, identities, receipts and permit state. A
claimed App publication with a retained tree and no commit has spent its
signing permit. Lost authorization or object responses can leave unreferenced
objects, and the attempt blocks without another signing request. Once prepared,
a restart can retrieve and verify only the retained commit. No step requires
the original coding workspace.

### Commit and branch

The publisher applies the accepted patch to the frozen Git index without
checking out files or running repository hooks. It sends the cumulative
changes to the [Git Trees API](https://docs.github.com/en/rest/git/trees#create-a-tree).
Added and edited UTF-8 files carry content. A deletion carries only a null
SHA alongside the file metadata. The returned tree must match `git write-tree`.
GitHub must already have the exact base tree and parent commit.
An unpublished integration snapshot cannot be substituted with a moving branch.

The [Git commits API](https://docs.github.com/en/rest/git/commits#create-a-commit)
receives only the reviewed message, candidate tree and sole source parent.
GitHub supplies the author, committer and signature under its
[bot signing rules](https://docs.github.com/en/authentication/managing-commit-signature-verification/about-commit-signature-verification#signature-verification-for-bots).
The publisher reads the object and attributed account back from GitHub.
It requires a valid verified signature, matching bot type, login, numeric
user ID, Git author name and email, DCO trailer, exact parent and candidate
tree. It checks the signed payload and reconstructs the signed Git object for
transport only when its hash equals GitHub’s commit ID. There is no unsigned
fallback or personal key access.

After retaining that identity and rechecking the destination, the publisher
consumes the write permit **before** advancing the ref. A Git lease requires
an absent branch for a new task or the exact reviewed head for a revision.
A revision also requires the original open PR, repository, marker and base.
A concurrent human change blocks the update. Approval for a revision never
authorizes replacement of PR text or creation of another PR.

### Draft and uncertain results

On confirmed push, a new task checks all PR states for the exact branch,
head, base, repository and marker. An existing match preserves its identity.
With no match, current authority and an unchanged head, the publisher can
send a single draft request with maintainer branch modification disabled.
Creating and uncertain states recover only through reads. If a response is
lost or the publisher exits between the ref update and draft creation, an
unmatched branch may remain. Inspect it before deciding how to proceed.
An unobserved request never justifies a second write.

Each workspace and repository pair has one active writer. When a write
becomes uncertain, the attempt retains its commit and tree for read-only
reconciliation and releases the writer slot. The next poll compares queued
creation times with reconciliation lease deadlines. A renewed recheck yields
to queued work. Older rechecks take precedence over newer arrivals once
their leases expire.

## Credentials and cancellation

The control plane mints an installation token for the selected repository
after authorization. Recovery requests read access. The publisher Pod has
a disposable workspace and no Kubernetes, database or coding credential.
Git receives authorization through the process environment. Project code
does not run there. Static fixture credentials and unsigned Git fixtures
are limited to explicitly enabled, isolated acceptance endpoints.

Cancellation fences pending work before consumption of the write permit.
Once consumed, the application cannot promise that no external action occurred.

## Observation and validation

`GetTaskAttempt` exposes the publication state, branch, base, commit and tree IDs,
verified bot login and user ID, PR identity, blockers and evidence digests.
Compare the head and signature on GitHub. Keep the command receipt for replay.
The PR description identifies requested acceptance criteria, managed checks,
source, patch, snapshot and artifact. It states the limits of automated checks.

Credential-free tests exercise typed requests, signature and identity checks,
exact Git object restoration, lease conflicts, ownership, approval and receipt
replay. Qualification with an installed GitHub App requires an approved live
publication and independent observation of the signed PR head.
