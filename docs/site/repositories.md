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
    catalog -->|Workspace selects it| available(["Available to workspace projects"])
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
    verify -->|Invalid content and replacement authorized| build
    verify -->|Other verification failure| blocked
```

## Connect source access

Install the GitHub App on the account that owns the repository and grant it
read access to **Contents** for that repository. Save and validate the
connection under **Configuration → Source control → GitHub**. On the
**Repositories** page, selecting the connection discovers repositories visible
to the installation. Discovery expects one active installation for the selected
App. With more than one, use a connection backed by an App with a single
installation.

**Connect repository** checks the selected repository and records it in the
catalog. The entry retains its GitHub installation, repository identity and
source connection. See the [connection configuration reference](configuration.md).

## Use it from a project

Add the catalog entry to **Workspace settings → Workspace repositories**.
Every project in that workspace can select the repository, even while runtime
preparation is pending. A change request associates its selected repository
with the project. See [Workspaces and projects](projects.md).

## Inspect Ayni setup

The **ayni** tab resolves the default or selected branch to a commit and checks
its committed `.ayni.toml`, managed `.ayni.lock` and trusted public signing
keys. **Check ayni.lock** is read-only. The findings identify the inspected SHA,
policy and lock digests, locked tools and trusted key IDs. If the branch
advances, inspect its new head before approving a preparation.

## Set up a signer

The deployment needs an enabled signer, and the repository must trust its
public identity under `environment.certificate.trusted_keys`. The signing key
name and public key must match. A change to either requires a new trust entry
or an update to the existing one, plus a regenerated lock.

- **Reviewed trust PR.** When the signing-key trust entry is the remaining
  blocker, the lock check offers a signing key update. Review the repository,
  target branch, inspected commit and public key. **Open PR** proposes the trust
  entry and regenerated lock. This operation requires GitHub App write access
  to **Contents** and **Pull requests**. After a maintainer merges the PR,
  refresh its status and check the merged commit.
- **Manual update.** Copy the signer's public trust entry into `.ayni.toml`,
  preserving other trusted keys. Regenerate `.ayni.lock` with the repository's
  supported Ayni CLI and commit both files. Inspect the resulting commit.

See [Configuration](configuration.md) for registry and signing connections.

## Prepare a runtime

An enabled Kubernetes runtime profile, a registry connection and a trusted
signer are prerequisites. Each preparation binds the inspected source, lock,
platform, registry destination, signer and time/build allowance to one approved
run. The operator chooses which registry operations the run can perform.

| Registry result | Preparation behavior |
| --- | --- |
| A candidate image exists | Pull by digest, verify the image content and certificate, and run independent managed compatibility checks. |
| The image is missing | Build, certify and publish only with build permission. Pull the published image for the same verification checks. |
| Existing content is invalid | Replacement requires both build and replacement permission. |
| The registry is unavailable | Record the lookup failure. Resolve the connection problem before starting another operation. |

The registry namespace and repository determine the image destination. For
example, `ghcr.io/ayni-oss` and `ayni-oss/sandbox` produce
`ghcr.io/ayni-oss/sandbox`. The tag has the form
`ayni-<arch>-<lock fingerprint>`. The runtime record identifies the verified
image by its immutable digest.

## Check runtime status

**Runtime ready** requires verified content, a passing managed compatibility
check and completed cleanup. The local development profile reports
**Development runtime ready**. **Status** retains inspection and preparation
history. A coding run can use the verified image when its reviewed source
commit has a matching lock. The worker's patch then receives its own managed
quality checks. See [Coding and publication](delivery.md).

## Recover a failed or interrupted check

| Where progress stopped | Recovery |
| --- | --- |
| Source connection | **Recover status** reads the pending connection result. **Retry same connection** repeats the original request. If the App or its access changed, review the current connection and repository selection. |
| Commit inspection | Repeat **Check ayni.lock** to recover the pending request for its original SHA. Start a fresh check for a newer commit. |
| Runtime preparation | Reopen the accepted operation to inspect its stage, failure and cleanup status. Retry with its original inputs and allowance, or start a new preparation to change them. |
| Image publication | Recovery checks the intended image in the registry. Readiness follows only after readback, verification and cleanup complete. |

## Request a change

Once the repository is available in the workspace, a project can
[request a change](delivery.md#request-a-change) or
[revise an open pull request](delivery.md#revise-an-open-pull-request).
