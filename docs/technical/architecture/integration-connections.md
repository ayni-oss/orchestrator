# Integration connections

## Configuration surface

Import credentials from a private file with
`cargo xtask dev import --env-file dev/.env --name "Local development"`.
Reuse the existing connection name when refreshing. The importer talks directly
to the control plane over loopback gRPC. See
[local development](../operations/local-development.md) for credential groups
and deployment prerequisites. Keep secret values out of shell arguments and logs.

Use the [developer CLI](../operations/developer-cli.md) to select a project,
review discovered models and set the project model, connection and limits with
`project model`. Use `repo connect`, `repo allow` and `repo attach` for catalog,
workspace and project scope. Runtime preparation separately freezes registry
and signer revisions. See the [runtime profile requirements](runtime-preparation.md#local-development-exception)
for the local-only exception to Kubernetes qualification.

`ConnectionService` admits manual App credentials, changes enabled state, validates
saved candidates, lists connections/history and recovers a command by its original
idempotency key. Provider and capability are separate: GitHub currently implements
`source_control` and `container_registry`; OpenAI implements `llm`. Each GitHub App connection has a stable App ID. Connect a different App as a
separate named connection.

## Storage and authority

PostgreSQL owns connections, immutable credential revisions, safe command receipts
and operation history. Credential values have no application-level encryption.
Hosting owns disk/database and backup encryption, database access control and
transport protection. Local development requires no encryption setup.

`workflow_connection_credentials` is separate from safe metadata. PUBLIC has no
access; the trusted runtime role can insert/read revisions but cannot update or
delete them. Workers have no database credentials. Selected OpenAI turns freeze the active credential revision at admission under the
connection lock. Disabling blocks new admissions without changing retained work.
Credential-bearing consumers use a fresh session generation per turn, including
credential changes. Late terminal cleanup therefore cannot delete a later turn's
consumer or mount. The
supervisor authenticates to the internal `/v1/session-credential` endpoint with the
exact accepted, claimed command. Only that owned session's frozen credential is
returned; this endpoint is absent from public RPCs and the gateway allowlist. The
supervisor creates an immutable, session-labelled Secret and mounts it read-only
in the worker. The worker has no database credentials. Terminal acknowledgement
removes the consumer Pod before deleting its ownership-checked derived Secret;
the retained route resumes cleanup after interruption. PostgreSQL remains authoritative.

Credentials are write-only through the product. Safe receipts contain the command's
non-secret fields and a credential revision reference. Exact credential retries
compare with protected storage, never with an extra plaintext copy or an unkeyed
credential hash in receipts. The importer derives a stable save key from public identity
and revision fields. On a repeated import it checks for the previous receipt
and uses the server's exact replay check to recover matching material.
Changing credential material requires an explicit new revision. Previous
receipts and accepted history remain available.

## Validation and rotation

Saving credentials admits an operation and candidate atomically; it does not claim
access success. The importer validates after save or receipt recovery. The GitHub validation RPC resumes that operation, signs an App JWT and makes a
bounded, non-redirecting read to GitHub's fixed `/app` endpoint.
It verifies the observed App ID and retains only a closed safe reason vocabulary.
It does not establish repository installation access or runtime readiness.

Acceptance checks the candidate, connection revision and enabled state under a row
lock. A superseded or disabled generation cannot activate. Successful validation
promotes the candidate; a rejected candidate preserves the previous active revision.
An outage or rate limit leaves the operation resumable with its original identity.
Concurrent validation reads are harmless; accepted terminal outcomes are stable.
Enabling/disabling uses exact revisions, preventing stale clients from overwriting
current configuration. Re-enabling does not validate or promote a candidate.

`ConnectionService` exposes credential rotation, operation history and deletion. Revalidation retries a pending candidate or reports a
check of the active key. Deleting a connection disables it permanently and removes
it from configuration lists. PostgreSQL retains its receipts and credential
revisions for existing references. GitHub owns App installation and key revocation.

OpenAI validation uses the standard `/v1/models` endpoint, retaining only bounded
model identifiers. No paid conversation is sent by validation. Model discovery does
not establish compatibility with the conversation execution API. Custom endpoints
are outside the connection contract. Selected connection sessions always use
the standard OpenAI endpoint; existing isolated provider fixtures remain separate.

GHCR configuration requires an explicit `ghcr.io/organization` destination and
separate push/pull usernames and classic PAT inputs. Destination and account
identities are immutable; create another named connection to change them. Candidate
validation independently checks each credential against its configured GitHub
account at `/user`, then makes an unscoped GHCR token request. An anonymous
registry token cannot substitute for authenticated account identity.
Runtime preparation appends the lowercase repository name: `ayni-oss/sandbox`
with `ghcr.io/ayni-oss` selects `ghcr.io/ayni-oss/sandbox`.
Existing package-level connections are normalized to their organization with a
revision increment; frozen operations and history keep their original destinations.
Pending credential candidates must be saved again before validation.
It does not establish package permissions. Runtime operations must report authentication,
push and pull failures at their actual stage; no disposable test image is required. Guided GitHub App setup remains outstanding. Saved source connections support installation/repository discovery and shared project associations through the repository catalog.

Source access, registry validation, task execution and publication remain separate
authorities. No operation in this foundation creates GitHub branches, PRs or images.

## Qualification

The PostgreSQL gate exercises exact retries, restart reads, failed rotation,
disable/late-validation fencing, concurrent updates, safe history and immutable
credential privileges. Use synthetic credentials for deterministic recovery,
redaction, negative key validation, stale revisions and selection checks.
Qualify the optional gateway's same-origin protection independently.
Report live GitHub, GHCR and OpenAI checks separately with the actual deployment
configuration and approved credential scope. Local operator access requires
a trusted machine and control-plane access.

## Shared repository catalog

Use `repo connect OWNER/REPOSITORY --connection ID` to select the source from
a validated GitHub App connection. Review the installation and repository.
Use `repo allow REPO` for each workspace requiring access, then `repo attach REPO`
for each project. Several workspaces can use the same catalog entry.

`RepositoryService` provides bounded v1 discovery, connect/recovery/history,
catalog reads and project associations. PostgreSQL migration 32 stores immutable
provider repository identity, the source connection and installation, connect intent,
accepted metadata and exact association receipts. Catalog records are append-only;
removal and source rebinding require a later explicit lifecycle contract.

GitHub requests use the fixed API origin, bounded response bodies and timeouts.
For source reads, the saved App credential creates installation tokens with
Contents and Metadata read permissions. Runtime signing-key proposals use the
same App with permissions scoped to reading PR status or opening a draft PR. Connecting restricts that token to the selected repository
ID and checks GitHub's returned identity; client-supplied names and branch values grant no authority.
Tokens and provider response text never enter catalog receipts or diagnostics.

Connect intent freezes the connection revision and credential reference before
external reads. Disabling or rotating that source fences acceptance; an outage or
rate limit retains a resumable operation. Exact retries recover one receipt,
including after a lost response or process restart. History includes safe reasons,
source-access stage and accepted/update times; structured logs retain operation IDs.

An existing provider repository cannot silently move to another source connection.
Association commands validate workspace/project ownership, reject disabled sources
for new use, and retain exact retry receipts. Associations expose no credentials or
conversation history and confer no execution or publication grant.

**Connected** means source access was observed at connection time. It does not
establish current availability, committed Ayni compatibility or runtime readiness.
Task source verification and runtime artifact selection require separate checks.

Test catalog authority and recovery with synthetic source credentials against
PostgreSQL and gRPC. Qualify live GitHub access, registry permissions and runtime
preparation independently.

## Frozen static Ayni inspection

The private API lists branches through `ListRepositoryBranches`.
The service reads one bounded page using the catalog entry's installation and
repository-scoped credential, and checks the source connection revision before
and after the provider request. Selecting a branch still requires resolving its
head to an exact commit before inspection. Runtime onboarding separates
integration checks, branch inspection, review and start, preparation, and
verification. Starting a run requires an explicit action and submits the
reviewed commit and integration revisions. Use `repo inspect REPO --base BRANCH` to inspect
the resolved head. Read `repo status REPO` for readiness. The API exposes
`ListRepositoryInspections` and `GetRepositoryRuntime` for detailed evidence.

The lock check reports whether the selected signing identity's name and public
key match the inspected commit's trust policy. An interrupted check first looks
up its saved receipt, then retries the same commit and idempotency key if needed.

`InspectRepository` accepts an existing catalog ID, the reviewed source connection
revision and a full lowercase commit SHA. It records intent before GitHub reads;
repeating the exact request recovers the same operation. History and recovery reads
never resume external access. Source rotation or disablement fences late results.

The installation token is scoped to that repository with read-only Contents and
Metadata permissions. Commit and tree identities are checked; required blobs come
from that frozen tree, with their Git object identity and size independently
verified. Policy and lock bytes produce retained SHA-256 digests. Repository files
are never executed, and raw provider errors and source bytes are not returned.

Static evaluation consumes `ayni-core` and `ayni-environment` from Ayni 0.16.2 at
`8eb4c7c8abcbd7ecb4bbda26e0140b58ffcfc6dc`. These public APIs validate policy,
lock schema/recipe/fingerprint, locked input digests, host architecture and public
trust fingerprint consistency. This fallback is needed because the CLI has no
standalone read-only lock inspection command. It adds no dependency from Ayni to
Orchestrator and accesses no private signing material.

| Limit | Behavior |
| --- | --- |
| Source selection | Full 40-character lowercase commit SHA; branches and tags rejected |
| GitHub responses | Bounded to 1 MiB each; truncated trees rejected |
| Snapshot | At most 256 required regular files, 512 KiB each, 8 MiB total |
| File paths | Repository relative; symlinks, submodules and escaping paths rejected |
| Provider work | 25-second request deadline; transient provider/local unavailability and rate limits retain the same retry identity |
| Static result | Bounded to 64 KiB; retained independently of client lifetime |

A completed inspection can contain blocking findings. Missing or invalid inputs
produce corrective findings rather than runtime readiness. Every result retains
pending adapter-discovery and runtime-verification requirements. Registry setup,
signer admission, trust-change PRs, image preparation and task handoff require
separate commands. Reading or inspecting a repository never opts it into builds.

Exercise retained results, exact commit input, recovery after response loss and
conflicting retries through private-v1. Synthetic GitHub credentials and seeded
findings cannot establish live source qualification.

## Runtime preparation foundations

Runtime preparation combines immutable GHCR discovery, the trusted content verifier,
public signer references and a durable Kubernetes supervisor. See the
[runtime operation contract](runtime-preparation.md) for stages, grants, deployment
requirements and recovery. A configured connection is a capability; successful
publication/pull evidence comes only from actual execution.

Runtime signing supports deployment-gated server generation or raw Ed25519 seed
import. Public durable setup intents retain idempotency, name, Key ID, mode and
public identity. The service creates an immutable Kubernetes Secret and records
its name and exact UID. PostgreSQL and receipts contain no signing seed.
Generated private keys never leave the service through the API. Recover the
original setup after response loss. A missing imported seed requires supplying
the exact same material again.

The `SaveRuntimeSigner` RPC also accepts an administrator-provisioned immutable Secret
reference with the reserved `ayni-runtime-signer-` name prefix. The namespace
belongs to deployment configuration. The supervisor checks Secret immutability
and UID before and after certification; the independent certifier checks
private/public key agreement before signing.

Signer changes use exact command receipts and immutable public revisions. Rotation
and enable/disable operations fence stale versions. Reads and lost-response
recovery return public configuration only. Disabling signer setup or uninstalling
Helm retains the signing namespace and keys. Disabling or deleting a signer
reference prevents new use. Kubernetes retains the signing Secret, and PostgreSQL
retains existing revisions and receipts.

Registry failures distinguish absence from access denial, rate limiting, outage,
malformed data and unsupported platform. Manifest/config bytes must match their
digests. Discovery grants no verification or replacement authority. Publication
uses `ayni-<arch>-<lock fingerprint>` for discovery and publication, without
orchestration IDs, and retains its expected digest before the push. Tags are mutable
locators; uncertainty requires exact digest readback rather than an automatic rebuild.

`backend/workers/runtime-verifier` uses pinned public Ayni contracts against the
actual candidate root without executing its CLI. Its `content_verified` result
covers certification/content. A separate credential-free managed probe prepares
frozen source, executes the candidate's exact trusted CLI under source/network
isolation and validates the typed completion artifact. Source quality and runtime
compatibility remain distinct. Readiness requires both checks, confirmed cleanup
and current configuration selections.
