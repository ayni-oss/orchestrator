# Connect a repository

Connect a GitHub repository once, then attach it to projects in any workspace.
This local operator flow establishes source access and supports exact-commit static
Ayni inspection. With a configured Kubernetes runtime profile, you can also
prepare and verify an immutable runtime image.

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart LR
    A[Choose a GitHub App connection] --> B[Discover installations]
    B --> C[Choose and connect a repository]
    C --> D[Attach it to a project]
    D --> E[Reuse it in another workspace]
```

## Connect source access

1. In **Configuration → Source control → GitHub**, save and validate an existing GitHub App connection.
2. Install that App on the GitHub account that owns your repository, with **Contents: read** permission and access to that repository.
3. Open **Settings → Repositories** in the sidebar, expand **Find repositories on GitHub**, and choose the source connection.
4. Choose **Discover installations**, select the owning account, then choose **Discover repositories**.
5. Choose **Connect repository** for the repository you want to use. If you need a new GitHub App connection, add it in the discovery panel and continue with it selected.

Available repositories appear as compact cards, like projects. Open a connected
repository card to see its **Status** and **ayni** tabs. The connection
status appears next to the repository name. Select the info icon in the header or
**Source integration details** in the card’s three-dot menu to see the GitHub
connection, IDs, and connection time. Connected source
access does not mean a runtime is ready or a task can execute.

## Use it from a project

The current UI attaches catalog repositories directly. Alpha will add workspace
repository availability so projects select a subset; that restriction is not yet
enforced. See [the planned workflow](alpha.md).


Open **All workspaces**, choose a workspace card, then choose **Repositories** from the project card’s three-dot menu. Select a
catalog repository and choose **Attach repository**. Repeat this in another
workspace to reuse the same repository without sharing conversations or credentials.

## Recover a failed or interrupted check

Expand **Connection history** on the repository list to see the source-access stage, its safe failure reason and the
operation identity. An unavailable or rate-limited GitHub check can resume through
**Resume source check**. If the browser loses a save response, **Recover status**
reads its retained result; **Retry same connection** retries the exact selection.

If you change or disable the source connection during a check, refresh and connect
again using the current configuration. Failed authentication requires correcting
the saved App connection or its installation access.

## Check runtime status

Open a repository card and choose **ayni**. The tab loads saved status
without starting a preparation. It shows the inspected commit, known setup issues
and the next step together. Choose **Configure runtime** to review the registry, named signing key, platform and allowance. **Build and publish runtime** starts one server-owned run: it reads the latest default branch, inspects Ayni setup, then builds if needed, certifies, publishes and verifies the image. A missing setup input or disabled build profile stops the run with an actionable issue. The step list highlights the current part of onboarding, from integration setup to verification. Open preparation details for technical evidence and history. Current progress and recovery controls stay visible. Previous preparations and inspection attempts are collapsed into history. Inspection findings include their
saved date and Ayni version. The lock check resolves the selected branch and
inspects its latest commit.

If inspection is interrupted, recover or retry that exact request before another
recheck. Recovery keeps its original SHA even if the branch has advanced. A new
recheck creates a fresh request.

A ready result applies to the exact inspection and platform shown. It does not
establish readiness for another commit. Interrupted commands show receipt recovery;
failed preparations show their reason; pending cleanup and uncertain publication
remain separate from readiness. Deployment prerequisites are checked when a
preparation is requested.

## Inspect Ayni setup

Changing **Runtime branch** automatically runs **Check ayni.lock**. Choose
**Default branch** to check the repository’s default branch. Use the refresh
icon to check the current selection again. The report shows the exact commit.
If the branch advances after review, check it again before starting a new run.
A named branch requires a check before preparation.

In **Status**, open **Inspection history** and select the ellipsis next to the
result to see findings, policy and lock digests, locked tools and trusted public
key IDs.
**Previous preparations** and **Inspection history** show up to five entries per
page. The next two pages load when you reach the last cached page. Use the arrows
below each list to browse older or newer entries.

If the response is interrupted, reopen the repository’s **ayni** tab and choose **Recover inspection**. Use
**Retry same inspection** when GitHub becomes available again. A new commit needs
a new inspection; earlier results remain in history.

Static inspection does not start tasks or build images.

## Set up a signer

Open **Configuration → Runtime signing** and choose **Add signing key**. Enter a
key name, such as `project-2026`. This name is the actual trust-policy key name,
not a separate display label or a generated fingerprint. You can add multiple named
keys and manage each one from the list. Choose
**Generate a new key** to let the server create and store a private key, or
**Generate with backup** to create a key in your browser, download its private seed once, and save the signer using that seed. Store the download in a trusted secret store. You can copy the public key from the signer list at any time. Choose **Import an existing key** to paste or select a file containing the raw value of
`AYNI_ENV_CERTIFICATE_SIGNING_KEY`: 64 lowercase hexadecimal characters, with an
optional final newline. Do not include an environment assignment or quotes.

The server stores the key in an immutable signing Secret and returns its public
identity. Imported private material is cleared after submission and is never saved
in browser storage. The server never returns private keys. Browser generation keeps the seed in memory until you save or close the form.
If a response is interrupted, reload and choose **Recover signer setup**. Recovery
continues the same request. If an import needs material again, re-enter the same
seed; a different seed cannot replace that retained identity. If a rejected setup
has no receipt, correct its key name and resume with the same recovery
key. An interrupted request must be recovered before starting another.

To correct a saved key name, choose **Edit**, change **Name**, and save. This creates
a new public configuration revision while preserving the signing material and
previous receipts. Update the repository trust entry and regenerate its lock to
use the corrected name; frozen preparations retain their original identity.

Expand **Repository trust policy** on the saved signer and copy its public entry
into the existing `environment.certificate.trusted_keys` configuration in
`.ayni.toml`, preserving other trusted keys. If it uses inline tables, edit that
configuration rather than adding a duplicate table. Commit the policy and regenerate
the lock with the supported Ayni version, then inspect that commit again. Signer
setup does not automatically trust the key or authorize a build.

Signer setup must be enabled by the deployment administrator. The advanced
**existing Secret reference** option remains available for a signing identity
already provisioned by an administrator. Disabling a signer prevents new use
without deleting its stored key. Deployment removal also retains signing keys;
ask the administrator to review any permanent cleanup separately.

## Prepare a runtime

Your deployment administrator must first enable a Kubernetes runtime profile.
Local testing may use an explicitly enabled development profile; the UI labels
its results **Development runtime ready**, without claiming cluster qualification. In **Configuration**, select a registry connection and set up a signer.
The committed repository policy must trust that signer.

On the repository’s **ayni** tab, choose **Configure runtime**. Review the registry, named signer, platform and time/build allowance. You can add a registry or signing key from this form and continue with it selected. A single available registry and signer are selected automatically. Enable building to permit an absent image to be built and published, then choose **Build and publish runtime**. The server checks the latest default-branch commit and continues the complete pipeline without further browser actions. Leave building
disabled to check an existing image. Enable building for a confirmed missing image;
replacing an invalid image requires the separate replacement choice.

The operation shows source, build, certification, publication, verification and
cleanup progress. **Ready** requires independent content and managed compatibility
checks plus completed cleanup. A connected repository or a successful build alone
does not establish readiness. Runtime compatibility is separate from whether the
repository's quality checks pass.

Reload to recover retained operations and exact save receipts. Cancel stops the
workload and cleans its resources. Retry preserves the original inputs and
allowance; change the inputs or allowance by starting a new operation. If publication
was interrupted, recovery reads back the intended image before trying another action.
Registry access failures are reported when registry operations execute; correct the
configured connection before starting a new operation when its credentials changed.

Verified runtime selection for project plans and tasks follows in the next slice.

The reviewed settings are retained on the server. Closing the browser does not
interrupt an accepted run. **Prepare latest commit** reuses those settings for one
new bounded run; **Change runtime settings** lets you review them first. No build is
started merely by opening a repository, and there is no recurring build permission
or automatic rebuild on every push in this flow.

For `ayni-oss/sandbox`, a registry connection at `ghcr.io/ayni-oss` produces
`ghcr.io/ayni-oss/sandbox`. Published images use
`ayni-<arch>-<lock fingerprint>` tags, such as `ayni-arm64-<lock fingerprint>`.
The lock fingerprint identifies the committed `.ayni.lock`. The runtime status shows the destination and an **Open
registry package** link. It shows an immutable image reference after publication
is confirmed by retained evidence. An intended digest or uncertain push does not
establish publication. Verification and cleanup must still finish before **Runtime
ready** appears.

## Request a change

Open **Project settings → Open project requests**. Choose an attached repository,
describe the result you want, and list the files the worker may read and edit.
Create the plan and review its branch and file scope before approving it.

Select the approved task and choose **Review coding run**. Check the commit,
verified image and limits. **Approve and run code** starts the worker. Refresh
its status to see the patch and managed checks. After the checks pass, choose
**Review publication** and approve the draft PR.

To refine an open PR, select its task and choose **Continue on this PR**.
Describe the revision and review the plan, coding run and publication again.
Orchestrator checks that the original PR is open and its head still matches
your reviewed commit before pushing the revision. A changed head requires a
fresh review. You decide when to merge in GitHub.
