# Workspaces and projects

A workspace controls which catalog repositories its projects may use. A project
belongs to one workspace and owns a goal, agent settings and conversations.
Several projects can work on the same repository with separate instructions
and request histories.

## Project onboarding

Project creation takes a workspace, name and goal. It initializes the project's
agent settings. Repository availability comes from workspace membership and can
change after project creation.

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

## Set up a project

1. In **All workspaces**, choose an existing workspace or create a named workspace.
2. Open the workspace and choose **New project**. Give the project a name and a goal that describes the outcome you want.
3. In **Workspace settings → Workspace repositories**, select the repositories to make available. If a repository is missing, [connect it to the catalog](repositories.md#connect-source-access).
4. Open the project card to review its goal and agent configuration. For OpenAI, select a validated, enabled connection and a discovered model. Instructions, token budgets and idle timeout apply to this project. See [Configuration](configuration.md).

The workspace can start empty. A project can begin planning a repository change
as soon as the repository is available. The coding run later requires a
[verified runtime](repositories.md#prepare-a-runtime) matching the source lock.

## Request a change

**Open project requests** in project settings opens the project's request
conversations. A request selects one workspace repository and supplies an
objective and the files the worker may read and edit. The reviewed plan belongs
to that conversation. See [Request a change](delivery.md#request-a-change).

## Revise an open pull request

Start the follow-up from the published task in its project conversation. A
linked plan targets the existing PR branch. See [Revise an open pull
request](delivery.md#revise-an-open-pull-request) for the approval and head
checks.
