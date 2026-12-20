# Repository onboarding

A repository enters the shared catalog once its GitHub App connection confirms
source access. Two operations can then proceed independently. A workspace can
make the repository available to its projects, and an operator can prepare a
verified runtime for coding.

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    discovery["Discover repositories in the GitHub App installation"] --> access{"Source access confirmed?"}
    access -->|No| accessIssue["Resolve the connection or installation issue"]
    access -->|Yes| catalog["Record repository in the shared catalog"]
    catalog -->|Workspace allows it| available["Available to workspace projects"]
    available --> attach(["Attach to a project"])
    catalog --> inspect["Resolve the branch and inspect its exact commit"]
    inspect --> inputs{"Ayni inputs valid?"}
    inputs -->|No| findings["Report findings for this commit"]
    inputs -->|Yes| eligible["Review preparation settings"]
    eligible -->|One preparation approved| registry{"Image in registry?"}
    registry -->|Found| verify["Pull by digest and verify content and managed compatibility"]
    registry -->|Missing and build authorized| build["Build, certify and publish the image"]
    build --> verify
    registry -->|Lookup fails or build permission needed| blocked["Report preparation issue"]
    verify -->|Verified and cleaned up| ready(["Runtime ready at verified digest"])
    verify -->|Other verification failure| blocked
```

## Connect source access

Install the GitHub App with read access to **Contents** for the intended
repository and [import its connection](configuration.md#local-import-fields).
Use the full owner and repository name. The examples assume your App can
access `ayni-oss/sandbox`. Substitute a repository you are authorized to use.

```sh
orchestrator repo connect ayni-oss/sandbox
orchestrator repo status sandbox
```

Connection records the named repository in the shared catalog. If there are
multiple GitHub connections, add `--connection ID`. Use the catalog UUID
instead of a short repository name when names collide.

## Use it from a project

[Select a project](projects.md#set-up-a-project) first. Check the workspace
and project identities before changing access. Skip steps already shown
as complete in `repo status`.

```sh
orchestrator repo allow sandbox
orchestrator repo attach sandbox
orchestrator repo status sandbox
```

The first command makes the repository available to projects in the
workspace. The second associates it with the selected project. Look for
`workspace_available` and `project_associated` before requesting a change.

## Inspect Ayni setup

```sh
orchestrator repo inspect sandbox --base main
orchestrator repo status sandbox
```

Inspection resolves the branch to a commit and reads the committed
`.ayni.toml`, `.ayni.lock` and public trust entries without executing
repository code. Check the SHA, findings, policy and lock digests, and
enabled signers. Keep the same base for preparation and planning. Use
`main` for Ayni and `alpha` for Orchestrator. Inspect again if the branch
or source connection changes.

## Set up a signer

The repository must trust the enabled signer's **key ID and full public key**
under `environment.certificate.trusted_keys`. Two repositories can trust
the same public key under different IDs.

- For missing trust, add the reviewed public pair to `.ayni.toml`, preserve
  other trusted keys and regenerate `.ayni.lock` with the repository's
  supported Ayni CLI. Review both changes through the repository's normal
  pull request process. Inspect the merged commit.
- If the repository already trusts an existing signer under a different
  ID, verify the full public pair first. The local importer can register
  that ID for the same signing material.

```sh
cargo xtask dev import-signer --env-file dev/.env --key-id ID --public-key HEX
```

This requires the original enabled signer. The importer compares the
derived public key with the reviewed value and rejects conflicting or
disabled bindings. Use the resulting signer UUID when selecting `--signer`.

## Prepare a runtime

A verified runtime requires an enabled worker profile, a registry connection
and a trusted signer. Preview preparation with the inspected branch.

```sh
orchestrator repo prepare sandbox --base main --json
```

Review the commit, lock, platform, registry destination, signer and time
allowance. Add `--registry ID` or `--signer ID` when multiple connections
match. Even verifying an existing image runs repository code. To authorize
the exact preview, repeat the command with `--approve DIGEST` using the
returned `approvalDigest`.

| Registry result | Preparation behavior |
| --- | --- |
| An image exists | Pull by digest, verify the content and certificate, then check managed compatibility. |
| An image is missing | Building needs a new review with build permission. |
| Existing content is invalid | The CLI grants no replacement permission. Review the image with the registry operator. |
| Lookup fails | Check registry access and the exact destination before another attempt. |

If a build is needed, preview a separate allowance for at most one build.

```sh
orchestrator repo prepare sandbox --base main --build --seconds 1800 --json
```

Approving this preview may build repository code, sign a runtime certificate
and publish an image to GHCR. Verify the destination before approving.
For `ghcr.io/ayni-oss` and `ayni-oss/sandbox`, expect
`ghcr.io/ayni-oss/sandbox` with a tag of the form `ayni-<arch>-<lock fingerprint>`.

## Check runtime status

Run `orchestrator repo status sandbox --json`. Track the operation ID,
stage and reason. Wait for `content_verified`, `managed_compatible` and
`cleanup_complete` and check execution readiness. Record the immutable
`image_digest`. Docker Desktop images carry `development_only` status.
A coding run needs a verified image matching the reviewed source lock.
Each resulting patch receives its own managed quality checks.

## Recover a failed or interrupted check

Use `orchestrator pending` after a lost response. If necessary,
`orchestrator resume` retries the saved request with the same key.
Use `repo status` to inspect an accepted operation before authorizing
another. An interrupted image push needs registry readback, verification
and cleanup before the runtime is ready. A different branch head requires
a new inspection and review.

## Request a change

Once the repository is available in the workspace, a project can
[request a change](delivery.md#request-a-change) or
[revise an open pull request](delivery.md#revise-an-open-pull-request).
