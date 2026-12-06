# Orchestrator workflows

These flowcharts follow a single-repository change through the current local
workflow. Repository onboarding produces a catalog entry and, when needed, a
verified runtime. Project onboarding determines which repositories a request
can use. A request can reach plan review while runtime preparation is blocked.

## Repository onboarding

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

Static inspection reads the committed `.ayni.toml`, managed `.ayni.lock` and
trusted signer identities. An approved preparation can perform this inspection
itself. It uses a reviewed registry, signer, platform and build allowance on an
enabled runtime profile. If the repository needs a trust change, inspect the
merged commit before preparing it. Replacing an invalid image requires explicit
replacement and build permission.
See the [repository setup and recovery guide](repositories.md).

## Project onboarding

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    workspace{"Workspace exists?"} -->|No| create["Create workspace"]
    workspace -->|Yes| project["Create project with a name and goal"]
    create --> project
    project --> settings["Initialize project agent settings"]
    settings -->|Configure a model| model["Select a validated connection and save project model settings"]
    project --> members["List repositories available to the workspace"]
    members --> hasRepo{"Requested repository available?"}
    hasRepo -->|No| enable["Connect it to the catalog if needed, then enable it in the workspace"]
    enable --> scoped
    hasRepo -->|Yes| scoped(["Repository selectable for a project request"])
```

Every project in a workspace sees its current repository selection. A project
can exist before the workspace has any repositories. Model choice, instructions,
budgets and conversations belong to the project.

## Project request and coding run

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

A new request uses the repository’s default branch. A follow-up uses the
existing PR branch and links its plan to the earlier plan. The file scope and
approvals apply to the individual request. See the [request walkthrough](repositories.md#request-a-change).

## Pull request creation and iteration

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

Start follow-ups in the project request conversation. If publication is
interrupted, Orchestrator checks GitHub for the expected branch and PR.
An unconfirmed write stays unresolved. A changed head requires fresh review.
Each further revision starts from the new head under the same PR number.
