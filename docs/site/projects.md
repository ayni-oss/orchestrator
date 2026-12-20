# Workspaces and projects

A workspace controls which catalog repositories its projects may use.
A project owns a goal, model settings and conversations. Projects can
work on the same repository with separate instructions and request histories.

## Project onboarding

```mermaid
---
config:
  look: classic
  layout: elk
---
flowchart TD
    list["List workspaces and projects"] --> exists{"Project exists?"}
    exists -->|Yes| select["Select the project by name or ID"]
    exists -->|No| create["Create a project in a new or existing workspace"]
    create --> config["Review the model and token limits"]
    select --> config
    config --> access{"Repository available to workspace?"}
    access -->|No| connect["Connect to catalog and allow workspace access"]
    connect --> attach["Attach the repository to the project"]
    access -->|Yes| attach
    attach --> ready(["Ready to request a plan"])
```

## Set up a project

Use these commands after [installation](installation.md). The examples use
a project called `ayni-oss`.

```sh
orchestrator project list
orchestrator project create ayni-oss --goal 'Verify small Rust changes before delivery'
orchestrator project model
```

On a fresh installation, `project create` creates a matching workspace if
needed. Supply `--workspace ID` to choose an existing one. An unambiguous
existing project of that name is selected. The goal only applies to a new
project. To switch later, run `orchestrator project use NAME`, specify the
project ID for duplicate names or omit the name to choose interactively.

## Choose a model

New projects start with a scripted provider for deterministic fixtures.
[Importing an OpenAI key](configuration.md#local-import-fields) makes a
connection available. Run `orchestrator project model --json` to see your
current configuration, connection IDs and discovered model names.

Select a model that supports the Responses API and function calling. Model
discovery alone cannot verify those capabilities. The deployment must also
enable `providers.openai.enabled`. Replace `MODEL` and `ID` with the exact
values from your list.

```sh
orchestrator project model MODEL --connection ID \
  --input-tokens 32768 --output-tokens 8192 --total-tokens 40960 --json
```

Review the project, model, connection and limits. Repeat the command with
`--approve DIGEST` using the returned `approvalDigest`. Check the saved
revision with `orchestrator project model`.

The total per call must cover the input and output limits together. Input
includes file contents and tool definitions. Leave output space for complete
replacement files and extra input space for a repair. Each task also has a
separate allowance shared across attempts. Increasing the task allowance
alone leaves these project limits unchanged.

## Request a change

[Connect the repository](repositories.md#connect-source-access), allow it
in the workspace and attach it to the project. You can
[request a change](delivery.md#request-a-change) while preparing the runtime.
The coding run requires a [verified image](repositories.md#prepare-a-runtime)
matching the source lock.

## Revise an open pull request

In the published task's conversation, use `orchestrator continue` to
plan work against the existing PR head. See [Revise an open pull
request](delivery.md#revise-an-open-pull-request) for review and head checks.
