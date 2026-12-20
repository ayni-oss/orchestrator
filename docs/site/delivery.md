# Change requests and pull requests

A project change request delivers a scoped patch to one GitHub repository.
Plan approval admits the task, run approval starts work on reviewed inputs,
and publication approval authorizes a GitHub write. The project conversation
retains the plan, run outcome, checks and PR identity.

## Project request and coding run

Planning needs a repository available to the workspace. Execution also needs
a verified runtime matching the reviewed commit's lock. A request can reach
plan review while runtime preparation is blocked.

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    request["Receive objective, repository and allowed file paths"] --> scope["Check workspace membership and associate the repository with the project"]
    scope --> plan["Create a versioned plan in a new or existing project conversation"]
    plan -->|Exact plan approved| task["Admit task and resolve branch for run review"]
    task --> runtime{"Verified runtime matches the source lock?"}
    runtime -->|No| prepare["Wait for approved runtime preparation"]
    runtime -->|Yes| review["Review source commit, image digest and run limits"]
    review -->|Run approved| run["Recheck inputs and start worker if unchanged"]
    run -->|Inputs changed| taskReview["Require fresh run review"]
    run -->|Worker finishes| eligible{"Run completed with a patch and passing managed checks?"}
    eligible -->|No| evidence["Retain the result and surface the blocker"]
    eligible -->|Yes| publish(["Patch eligible for publication review"])
```

## Request a change

In **Project settings → Open project requests**, select the repository, enter
the objective and list the allowed files, one path per line. For example, a
request to “Add a short README usage example” can grant access to `README.md`
alone. **Create plan for review** records a versioned plan in the current or a
new conversation.

Review the objective, repository, branch and files before choosing **Approve
plan**. A first request uses the repository's default branch. The approval
binds the exact plan version and creates the task shown under **Coding and
pull requests**. See [Project onboarding](projects.md#project-onboarding) for
workspace scope.

## Review the coding run

**Review coding run** resolves the branch to a commit and selects the verified
runtime for the source lock. Review the commit, immutable image digest and
limits. **Approve and run code** rechecks those inputs before starting the
worker. If they changed, obtain a fresh run review. If the lock changed,
[prepare a matching runtime](repositories.md#prepare-a-runtime).

Use **Refresh status** to inspect the execution outcome, patch and managed
quality result. A completed run with a nonempty patch and passing managed
checks is eligible for publication. Review the patch against the requested
behavior. Model-backed coding also requires the deployment to allow model
requests. See [Configuration](configuration.md).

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
    repeat -->|New patch and checks pass| revision["Review patch and approve update to this PR"]
    revision --> match{"PR still open at reviewed head?"}
    match -->|No| blocked["Block update and report PR conflict"]
    match -->|Yes| update["Push to the same branch and verify the new head"]
    update --> reviewed(["Same PR ready for another review"])
```

## Publish a draft pull request

Enable publication for the intended workspace and catalog repository. The
installed GitHub App needs write access to **Contents** and **Pull requests**.
Select **Review publication** to check the destination, proposed branch and
base. Check the proposed title, description, bot identity and sign-off.
**Approve draft PR** authorizes publication of the checked patch. The publisher
verifies the GitHub App signature, bot identity, sign-off, source commit and
exact file tree before updating a branch. A failed check blocks publication.
The recorded link, PR number and commit identify the result on GitHub.

## Revise an open pull request

Select the published task and choose **Continue on this PR**. The follow-up
keeps the original repository and targets the PR branch. Review the new goal
and file scope, approve its plan and coding run, and inspect the new patch and
managed checks. Publication review identifies the PR to update.

Before pushing, the publisher checks the PR identity, open state and reviewed
head. A changed head blocks the write and requires fresh review. A successful
revision advances the head under the same PR number. If publication is
interrupted, recheck the same attempt. An uncertain write allows read-only
reconciliation. If no PR appears, inspect the task branch and publication
record before taking further action. The maintainer decides when to merge.
