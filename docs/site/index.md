---
layout: home
hero:
  name: Ayni Orchestrator
  text: From intent to reviewed delivery
  tagline: Use the command line to request a change, review what runs and inspect the evidence before opening a draft pull request.
  actions:
    - theme: brand
      text: Install and start the CLI
      link: /installation
    - theme: alt
      text: Explore workflow diagrams
      link: /workflows
features:
  - title: Project setup
    link: /projects
    details: Create a project and choose the model, repository access and token limits.
  - title: Repository onboarding
    link: /repositories
    details: Inspect a commit and verify its locked Ayni environment before running code.
  - title: Changes and pull requests
    link: /delivery
    details: Review the patch, managed checks and requested behavior. Authorize GitHub delivery separately.
---

## Contributor preview

The `orchestrator` CLI is the operator interface. Start the local backend
with `cargo xtask dev`. From another terminal in the same checkout, try
`target/debug/orchestrator project list`. An empty list is normal on a
new installation.

1. [Install the backend and CLI](installation.md) and [import connections](configuration.md).
2. [Set up a project](projects.md#set-up-a-project) and [connect a repository](repositories.md).
3. [Request a change](delivery.md#request-a-change) and review the plan, coding run and results.

Start with a single task in one repository. A draft pull request requires
accepted evidence, an authorized destination and your separate approval.
You can also export the patch and evidence for private review.

## Ayni and Orchestrator

[Ayni](https://cli.ayni.build) builds locked environments and measures code
against repository policy. Orchestrator records the plan, coordinates workers
and checks whether the result meets the requested behavior. The maintainer
decides whether to merge.

See [how it works](workflows.md), the [planned alpha workflow](alpha.md)
and the [roadmap](https://github.com/ayni-oss/orchestrator/blob/alpha/ROADMAP.md)
for the scope of the preview.
