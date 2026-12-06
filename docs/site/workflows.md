# How Orchestrator works

A change crosses three boundaries. The control plane records what was
approved. An isolated worker produces a patch and runs managed checks. A
separate publisher can write the approved result to GitHub. All three refer
to the same task attempt.

## Execution architecture

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    web["Local web application"] -->|Requests and approvals| gateway["Loopback API gateway"]
    gateway --> control["Control plane"]
    control -->|Records decisions and results| store[("PostgreSQL")]
    supervisor["Task supervisor"] -->|Polls for admitted work| control
    supervisor -->|Starts task pod| worker["Coding and managed checks"]
    worker -->|Reports attempt results| control
    publisher["PR publisher"] -->|Obtains publication authority| control
    publisher -->|Pushes branch and confirms PR| github["GitHub"]
```

PostgreSQL retains approvals, task attempts and publication results. A coding
attempt uses the reviewed source commit, runtime image digest and limits. Managed
validation checks the accepted patch against the frozen source. The publisher
receives repository-scoped GitHub access for the approved write. If the result
is uncertain, it reads back the branch and PR before another write can proceed.

## Repository onboarding

A GitHub App installation supplies source access. A catalog entry can become
available to workspaces immediately. Coding also needs a verified image for the
source lock and platform. [Repository onboarding flowchart](repositories.md#repository-onboarding)

## Project onboarding

A project belongs to one workspace, inherits its repository selection and has
its own goal and agent configuration. [Project onboarding flowchart](projects.md#project-onboarding)

## Project request and coding run

Plan approval admits the task. Coding approval binds the actual commit,
environment and limits. A completed attempt with a patch and passing managed
checks can enter publication review. [Coding run flowchart](delivery.md#project-request-and-coding-run)

## Pull request creation and iteration

Publication approval authorizes a draft PR or an update to a specific open PR.
Each revision has a newly reviewed plan and coding run. A changed head blocks
the write. [PR creation and iteration flowchart](delivery.md#pull-request-creation-and-iteration)
