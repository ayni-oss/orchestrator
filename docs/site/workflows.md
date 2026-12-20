# How Orchestrator works

A change crosses three boundaries. The control plane records what was
approved. An isolated worker produces a patch and runs Ayni and behavioral
checks. A separate publisher can write the approved result to GitHub.
All three refer to the same task attempt.

## Execution architecture

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    cli["Orchestrator CLI"] -->|Requests and approvals over local gRPC| control["Control plane"]
    control -->|Records decisions and results| store[("PostgreSQL")]
    supervisor["Task supervisor"] -->|Polls for admitted work| control
    supervisor -->|Starts task pod| worker["Coding, Ayni quality and independent checks"]
    worker -->|Reports attempt results| control
    publisher["PR publisher"] -->|Obtains publication authority| control
    publisher -->|Pushes branch and confirms PR| github["GitHub"]
```

The CLI opens a temporary loopback connection for the duration of a command.
Closing a watch leaves accepted work running. Use `orchestrator status` to
reconnect or `orchestrator cancel` to review a cancellation request.

PostgreSQL retains approvals, task attempts and publication results. A coding
attempt uses the reviewed source commit, runtime image digest and limits. Managed
validation checks the candidate patch against the frozen source. The publisher
receives repository-scoped GitHub access for the approved write. If the result
is uncertain, it reads back the branch and PR before another write can proceed.

## Repository onboarding

A GitHub App installation supplies source access. A catalog entry needs
workspace access and a project association. Coding also needs a verified
image for the source lock and platform. [Repository onboarding flowchart](repositories.md#repository-onboarding)

## Project onboarding

A project belongs to one workspace, selects its repositories and has
its own goal and agent configuration. [Project onboarding flowchart](projects.md#project-onboarding)

## Project request and coding run

Plan approval admits the task. Coding approval binds the actual commit,
environment and limits. Independent checks and any human judgments establish
acceptance alongside managed quality. An accepted patch can enter publication
review. [Coding run flowchart](delivery.md#project-request-and-coding-run)

## Pull request creation and iteration

Publication approval authorizes a draft PR or an update to a specific open PR.
Each revision has a newly reviewed plan and coding run. A changed head blocks
the write. [PR creation and iteration flowchart](delivery.md#pull-request-creation-and-iteration)
