# The alpha workflow

Today, use the [CLI](installation.md) to review a plan, run a task and
inspect its evidence. See [how it works](workflows.md) and the
[change request and PR guide](delivery.md) for the current single-repository
workflow. The remaining sections describe the intended alpha capabilities,
including broader project conversations and multi-task delivery.

## Choose the scope of work

A workspace brings together available repositories, instructions, context, skills
and MCP tools. A project tackles a chunk of changes and selects only the workspace
repositories it needs. Several workspaces can reuse a connected repository without
sharing their private project conversations.

The planned project conversation will retain research, decisions and
acceptance criteria across tasks. The current CLI supports a scoped draft
or a separately authorized planning request against a selected repository.

## Review the plan

Tasks are modular pieces of work. They can run independently, in order or as a
graph where a task waits for several other tasks. Independent ready tasks can run
in parallel within the approved allowance.

The plan chooses whether tasks share a PR, produce separate PRs or use linked
stacked PRs. Each PR belongs to one repository. Projects spanning repositories can
produce several linked PRs. You can follow each task to its commits, checks and
PR, including tasks delivered together.

Approval covers the exact plan and its selected repositories, permissions and
allowance. Execution and PR publication need explicit grants, which can be reviewed
with the plan. A new goal or expanded scope needs amended review.

## Let agents finish the work

Within the approved scope, agents inspect and change code, add or remove files,
update packages, write tests, build, run checks and repair failures. They continue
ordinary implementation and repair without asking you to approve each step.
They ask when an answer, more allowance or a scope/permission change is needed.

Ayni is the first supported environment and quality path for alpha. For a
repository with Ayni configured, Orchestrator reuses a verified runtime or builds
and publishes one when authorized. Dependency changes can require a newly prepared
environment before managed validation. Custom containers remain future work.

## Review the result

A task needs passing Ayni quality and evidence that it meets its acceptance
criteria. Coding completion, quality and PR publication are separate results. A
failed check remains visible with saved work and the next action.

Delivery ends at reviewable PRs. You retain merge authority. Results and unresolved
questions return to the project so you can decide what happens next.

Future inputs may start a project prompt from a GitHub issue or link work to a
milestone. See the
[roadmap](https://github.com/ayni-oss/orchestrator/blob/alpha/ROADMAP.md) for delivery
order and qualification requirements.
