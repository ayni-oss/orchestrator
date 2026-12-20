# Roadmap

Deliver an Ayni-first software factory through project chat, reviewed plans and
autonomous task execution. Alpha finishes at reviewable pull requests with passing
Ayni quality and evidence for the requested behavior. It does not merge or deploy.

The [alpha product contract](docs/technical/architecture/alpha-product.md) owns the
agreed scope, authority and completion rules. This roadmap owns delivery order and
milestone acceptance; each PR owns its implementation status and execution evidence.
Start fresh branches from current `origin/alpha` and target `alpha`.

## Alpha scope

- Connect Ayni-configured repositories and reuse or build, certify, publish and verify their locked runtime images.
- Configure a workspace's available repositories, instructions, contextual resources, skills and MCP capabilities. Projects own goals and model settings; conversations select task repository scope from workspace availability.
- Use project chat to research source, develop and validate plans, follow progress, answer questions and review results.
- Review modular tasks that run independently, sequentially or as a dependency DAG. The plan chooses how tasks map to pull requests within each repository.
- Authorize agents to inspect, edit, add and delete files, update dependencies and locks, write tests, build, run checks and repair failures within scope and allowance.
- Coordinate durable work through events while preserving PostgreSQL authority, frozen inputs, explicit permissions and recoverable external effects.
- Return linked tasks, commits, quality evidence and reviewable PRs to the project. Humans retain merge authority.

Ayni owns tool integrations, environment/lock semantics and quality evaluation.
Orchestrator consumes those public contracts and owns agent workflow, runtime
publication, isolation and delivery evidence. Ayni is the first supported runtime
path; custom containers are future scope, not an alpha support claim.

The first live project uses a repository with committed Ayni configuration.
Repository selection authorizes source reads and a report of missing inputs.
Keep human approval of the plan, execution, each environment build and each
exact PR publication separate. On Docker Desktop, development and deployment
acceptance share the retained environment, with one project workload or deployed
test running at a time.

After delivery, maintainers can return to project chat and request a revision
on the same open PR. Preserve its branch, review history and human commits.
Recheck the current head, acceptance criteria and managed quality before pushing
the next revision. Questions request an answer; expanded scope requires a reviewed
amendment. Incoming GitHub events remain future work.

## Starting point and gaps

The backend contains durable conversations, exact plan approval, isolated attempts,
managed quality, recovery, dependency selections, publication and execution history.
The current UI covers configuration, hierarchy, workspace repository selection,
static Ayni inspection and runtime preparation. The local Project Requests flow
supports reviewed coding, draft publication and revision on the same PR.

Projects inherit workspace repository membership and have independent model
configuration. Scoped planning can inspect an immutable repository snapshot
and retain citations. A reviewed Rust task can run several linked coding
attempts under one grant. Independent verification controls whether the
publisher can use its signed App binding. Historical quality results alone
cannot open a new PR. See the [self-development checks](docs/technical/operations/self-development.md).
Dependent task preparation still uses a trusted local helper. The live
two-repository workflow and the full web journey need qualification.

Runtime qualification is deployment-specific. The default Docker Desktop profile
remains disabled after failed network-policy enforcement. The separate native
arm64 Cilium profile has Node component and supervisor lifecycle evidence; live
GitHub acquisition, private GHCR happy-path publication and the broader Rust
workload envelope still need qualification. See
[runtime packaging](deploy/images/runtime-preparation/README.md) for measured limits
and exact artifact prerequisites, including the admitted Ayni 0.17.1 release with the Podman identity fix.

The [M1–M8 foundation roadmap](docs/technical/history/backend-foundation-roadmap.md)
is historical provenance. Its archival closes a planning phase, not product
acceptance. Preserve useful mechanisms and evidence; qualify changed source and
restore missing product capabilities rather than repeating a foundation programme.

## Delivery sequence

The first four milestones group the [24 backend increments](#backend-increments).
Use a generated Rust gRPC client as the first complete consumer. Each milestone
can span several focused PRs. Demonstrate the cumulative outcome before closing it.

| GitHub milestone | Scope | Completion evidence |
| --- | --- | --- |
| [Alpha 1 — Autonomous engineering](https://github.com/ayni-oss/orchestrator/milestone/9) | Developer CLI, API1–4, SPEC1–4, RUN1–3 and the planning, runtime and publication work needed for self-development | Demonstrate a rejected candidate and autonomous repair, model-generated signed drafts in Orchestrator and Ayni and a revision of the original Orchestrator PR. |
| [Alpha 2 — Intelligent project chat](https://github.com/ayni-oss/orchestrator/milestone/10) | PLAN1–4, RUN4 | Research source and project decisions with scoped skills and MCP tools. Take a reviewed plan through a real provider, worker and publisher to a draft PR and a revision on that PR. |
| [Alpha 3 — Resilient execution](https://github.com/ayni-oss/orchestrator/milestone/11) | OPS1–4 | Repeat the live task using durable events. Demonstrate cancellation, recovery, a dependency change with a matching verified runtime, and deployment qualification. |
| [Alpha 4 — Multi-task orchestration](https://github.com/ayni-oss/orchestrator/milestone/12) | DAG1–4 | Run sequential and parallel tasks across repositories, verify integration, and recover shared, separate and stacked PR delivery. Pass the [backend qualification gate](#backend-qualification-gate). |
| [Alpha 5 — Complete product experience](https://github.com/ayni-oss/orchestrator/milestone/13) | [Browser qualification](#e-alpha-qualification) | Repeat the complete journey in the current web application, including a real Orchestrator change, interruptions and recovery. Publish the tested Ayni integration matrix. |

### Alpha 1 self-development

Start from [PR #307](https://github.com/ayni-oss/orchestrator/pull/307) and
its read-only plan validation. Keep all five milestones. Bring forward the
parts of PLAN, RUN and OPS needed for a supervised single-task workflow.

| Delivery | Gate |
| --- | --- |
| 1.1 [Developer CLI](docs/technical/operations/developer-cli.md) | Complete a scoped existing-file task entirely from the terminal after installation. Retain the checked patch and evidence. |
| 1.2 Repository-aware planning | Research an immutable revision, cite inspected files and review independent checks without an operator-supplied file list. |
| 1.3 Autonomous engineering | Create code and tests, execute reviewed commands and repair a failure within one cumulative grant. |
| 1.4 Independent verification | Reject a quality-passing incorrect sandbox `ceil-div`, retain that attempt and accept its verified repair. Record the real provider's first-pass outcome separately. |
| 1.5 Signed delivery | Verify the App identity, tree, parent and signature before updating the expected head. Recover uncertain writes by reading GitHub. |
| 1.6 Self-development qualification | Use the CLI for Orchestrator progress tests and offline `workflow-diagnostic --help` against `alpha`, then revise the same PR. Deliver Node language parsing regressions against Ayni `main`. |

Qualify both committed Ayni 0.17.1 locks, trust, image digests, source and
storage limits. Preserve manifests, policy and locks during generated tasks.
Record approvals, failures, candidate history, checks, GitHub URLs and heads,
human edits and manual intervention. Patch export remains a fallback. Only
verified real drafts count. Record Docker Desktop's NetworkPolicy limitation
separately. Keep the existing web application working throughout.

## Capability areas

Areas A–E describe what alpha must support across milestones. For example,
Alpha 1 starts with operator-authored plans and adds scoped repository research.
Alpha 2 expands project context, memory, skills and MCP tools.

### A: Workspace scope and execution-ready repositories

Keep the catalog shared and repository identities independent of workspaces.
Manage catalog availability in workspace settings.
Make every available workspace repository accessible to project research.
Check workspace membership and the selected repository subset for each task.
Reuse the same repository and verified artifact across workspaces only after each
workspace makes it available; never share project-private context or authority.

Complete runtime acquisition, registry publication and verification on the admitted
profile, including real registry readback. Prepare source and verify dependency
ancestry on the server without per-task terminal commands. Freeze the
exact source, lock and image for each admitted attempt. A configuration
edit or removal blocks new use as appropriate but cannot rewrite existing attempts.
Local deploy/live setup prepares pinned worker and verifier tooling automatically
and selects the explicitly unqualified development profile; production admission
and full runtime qualification remain separate gates.

Repository onboarding should retain reviewed settings and carry one bounded run from the latest default branch through inspection, build, certification, publication and verification. Keep current progress, deployment blockers and the confirmed registry image visible; later runs may reuse reviewed settings without granting recurring builds.

Retain setup progress before review and bind each run to the reviewed commit
and integration revisions. Support reviewed trust PRs and reconciliation after
human merge. Preserve existing onboarding, signing key backup and connection
workflows throughout backend delivery.

The [repository delivery plan](docs/technical/research/repository-runtime-workspace-delivery.md)
details setup and handoff scenarios. Missing support, denied access, invalid trust,
outages and cleanup must remain actionable states rather than fallback execution.

### B: Grounded project chat and plans

Project chat supports continuing project progress, not just a single prompt/response.
Research tools read and search the selected repositories and retrieve earlier
project decisions and evidence with provenance even when runtime preparation
is blocked. Keep project context isolated. Define bounded context selection,
retrieval and compaction without silently losing original records.

Workspace instructions, context, versioned skills and scoped MCP grants are real
execution inputs. Projects select/refine them within workspace authority. Freeze
the revisions used for planning and execution; importing a skill grants no tool
permission. Qualify one actual MCP integration and skill-driven scenario.

Plans contain objectives, acceptance criteria, modular task specifications,
dependency edges, repository scope, environment impact, execution/publication
allowances and the chosen PR grouping/base relationships. Validate the graph
and surface preparation blockers. Approval and retry bind an exact version.
A separate execution decision covers the reviewed work, including
ordinary tool calls and repair rounds within its limits.

### C: Autonomous task to reviewable PR

The local single-repository path includes explicit file scope, approval before
coding and publication, and a reviewed follow-up on the original open PR.
The broader autonomous repair and multi-task delivery milestones remain open.

[PR #305](https://github.com/ayni-oss/orchestrator/pull/305) added the read-only
`ReviewTaskPublication` preview and a [generated-client scenario](backend/servers/control-plane/tests/support/same_pr.rs)
with fixture workers. Preserve that coverage and the [live delivery evidence](https://github.com/ayni-oss/orchestrator/pull/301).
The full live journey through a generated client remains to be demonstrated.

Replace the one-shot file-proposal limitation with a bounded engineering loop.
Give agents source research, file operations, command execution, test authoring,
build/test results and iterative repair. Apply reviewed scope and resource limits
without making a fixed file count the product's engineering capability boundary.

Handle dependency and Ayni lock changes through trusted validation and a matching
environment preparation path. Keep previous snapshots/evidence immutable and
retain candidate revisions before external effects. Workers cannot loosen policy
to silence findings or certify their own runtime/evidence.

Extend existing durable delivery for task commands, reports, authorization,
cancellation and decisions; replace the corresponding polling/HTTP ownership path.
Keep broker credentials outside the coding process. See the
[task event direction](docs/technical/architecture/task-events.md).

Ordinary implementation and repair consume the approved allowance without another
confirmation. Questions, scope changes, exhausted allowance and uncertain external
effects return to project chat with retained work and an explicit next action.
After acceptance, review and authorize the exact publication separately. Finish
at a reviewable PR. Humans retain merge authority.

### D: Complete project graphs and delivery

Preserve modular tasks and distinguish logical dependencies from PR layout.
A task can run alone, be sequenced or have multiple upstream/downstream edges.
The plan can group tasks into one repository PR or use separate/stacked PRs; tasks,
attempts, exact commits and PR relationships remain navigable in either case.

Prepare downstream source from selected accepted results even before publication.
Moving branches, upstream retries or a new plan cannot silently rebase an active
attempt. Integrate same-repository changes in isolation, resolve conflicts within
authorized work, and require amended review when the intended scope changes.

Cross-repository edges retain exact source/artifact or contract references and the
checks that establish compatibility. A Git ancestry check alone proves neither
cross-repository compatibility nor an integrated product result. Each PR belongs
to one repository; a project may have several linked PRs.

Validate the exact assembled source of each PR group with managed Ayni quality
and its acceptance checks. Passing task checks do not establish integration success.

Run independent tasks in parallel. A failed upstream blocks descendants while
unrelated work continues. Recover without duplicate execution or publication.
Expose graph readiness, running tasks, blocked edges, questions and delivery
status through the API. Derive project progress from accepted outcomes. Preserve
the evidence and human decisions behind every transition.

### E: Alpha qualification

Replay the complete workflow in the current web application through the canonical
APIs on the admitted workload profile. Cover setup, planning, approval,
single/sequential/diamond graphs, independent concurrency, environment-changing
work, tests, repair, PR layout and project feedback. Exercise at least one real
Orchestrator change and a project that selects multiple repositories from a
workspace.

Interrupt browser connections and execution owners at meaningful boundaries.
Prove scope isolation, exact command recovery, stale-generation rejection,
provider uncertainty, failed upstreams, cancellation, cleanup and publication
readback. A broker ACK, fixture patch or passing host check cannot close a product gate.

Publish the admitted Ayni integration support matrix with exact project shapes,
platform/tool combinations, execution evidence and blocked or unsupported cases.

Record three separate facts for each capability: backend implemented, usable in
the product, and qualified on the declared deployment. Alpha requires all three
for every in-scope journey. Existing retired browser profiles must be replaced or
explicitly superseded by runnable coverage, not bypassed to report success.

## Backend increments

The [delivery sequence](#delivery-sequence) groups these acceptance targets.
Use the [canonical v1 contracts](proto/README.md)
and [API inventory](tools/xtask/contracts/api-services.json) to check which
operations are available. Each PR identifies the milestone and increments it
advances and records the relevant success, failure and recovery evidence.

Exercise single-task recovery and input bounds as the verifier and worker
gain capabilities. Verify the supported Rust runtime, registry, signer,
isolation controls and available capacity early. Surface any missing capability
before a live run. An operator-authored plan can exercise SPEC1–SPEC4 with one
executable criterion while the research tools are under development.

### Workflow visibility and API consistency

Extend `ayni.orchestrator.v1` additively. Preserve service names and existing
field numbers. Separate planning, execution, verification and publication
internally. Derive live status from retained facts while keeping task admission
immutable. The server rechecks authority on every write.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| API1 | Expose `GetPlanRun` and paged `GetProjectExecutionSnapshot` with consistent revisions, scoped cursors, attempts, selected results, typed outcomes, usage, questions, blockers and next actions. | Restart the client during each stage. Recover after missed updates using snapshots, `WatchConversation` and `ListExecutionTimeline`. Distinguish waiting, running, failed, uncertain, cancelled and delivered work. |
| API2 | Return research, runtime, execution and publisher eligibility through `GetRepositoryReadiness`. Explain missing permissions and inputs. Align membership removal across storage, API and docs. | Revocation clears project associations in that workspace and prevents new use. Existing scoped receipts remain readable. Restoring membership cannot revive old authority. |
| API3 | Align plan, source, attempt, evidence and response limits across validation, storage and transport. Migrate retained data forward and use bounded artifact references for large payloads. | Round-trip all 31 upstream selections in a 32-task plan. Cover the 4,930-byte selection array that exceeded the original 4,096-byte input limit. Reject oversize requests before writes and replay earlier receipts. |
| API4 | Extend the Rust generated-client scenario into a reusable driver. Return typed errors with retry guidance and stable pagination. | Lose each command response and recover its original receipt. Reject changed inputs under the same key. Require a new read for stale reviews and distinguish uncertain effects from safe retries. |

### Execution permissions and independent acceptance

Apply the [approval and acceptance rules](docs/technical/architecture/alpha-product.md#reviewed-plans-and-autonomous-execution)
to reviewed runs, lower-level execution commands and continuations alike.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| SPEC1 | Use read-only `ValidatePlanVersion` for both operator and agent plans. Check repository and source identity, file operations, commands, cumulative limits, environment impact, criterion IDs and delivery groups against actual capabilities. | An unresolved scope blocks approval. A missing runtime blocks execution while research and plan validation remain available. |
| SPEC2 | Bind separate execution, build and publication approvals to the exact approved plan version and digest. Show and enforce reviewed limits in `ReviewTaskRun` and `StartReviewedTask`. | Plan approval alone starts nothing. Nondefault limits reach the worker. A changed commit, lock, image, permission or allowance requires fresh review. |
| SPEC3 | Freeze each candidate and its checks. Expose verifier results via `GetCandidateEvidence`. Use `RecordCandidateDecision` for documented human judgment on designated criteria only. | An incorrect result fails independent checks despite passing managed quality. A failed quality check also blocks acceptance. Reject missing, stale, inconclusive or self-certified evidence. |
| SPEC4 | Retain accepted candidates before publication. Bind `ReviewTaskPublication` and `StartTaskPublication` to candidate, patch, quality and acceptance digests, destination and expected head. | A failed candidate cannot release a child or publish. A changed candidate needs fresh verification. A reviewed revision preserves the PR number and intervening human changes. |

### Repository research and context

PLAN2 needs the access decisions in API2. Keep repository reads independent of
runtime preparation. Add graph and delivery fields as their behavior becomes
available to the validator.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| PLAN1 | Exercise a supported model through a read, tool result, continuation and terminal `propose_plan`. Diagnose unsupported sequences without retaining private reasoning in user evidence. | Obtain a real draft. Reproduce rejected tool sequences with fixtures. A lost provider response cannot trigger an automatic repeat call. |
| PLAN2 | Freeze repository identities and commits per research turn. Provide bounded list, read and search tools with retained path, range and digest. | Move a branch mid-turn. Every citation still resolves to its original observation. Deny cross-workspace reads and execute no repository code. |
| PLAN3 | Retrieve project decisions, evidence and instructions within a bounded context. Record selected revisions and omissions. Preserve original records. | A later conversation can explain a decision from the same project. Other projects' private history stays inaccessible. |
| PLAN4 | Version workspace skills and contextual resources. Restrict project MCP selections to workspace grants and freeze tool definitions and invocation evidence. | A real skill and MCP read inform a plan. Installing a skill adds no permission. Block unapproved mutations and reconcile uncertain effects. |

### Autonomous engineering and repair

Begin RUN1–RUN3 with structured task permissions and the independent verifier.
RUN4 also needs PLAN1–PLAN3 and a live execution profile. Repeat RUN4 after the
event cutover.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| RUN1 | Retain ordered model calls, tools, commands and checkpoints with IDs, input digests, decisions, results and cumulative reservations. Expose safe paginated `ListTaskSteps` separately from raw diagnostics. | Resume after the last committed result. Keep unknown usage reserved. Stop for reconciliation after an uncertain paid call. |
| RUN2 | Support separate file reads, edits, creates and deletes plus isolated build and test commands with bounded time, storage and output. Verify the resulting diff independently. | Create a permitted new test file. Reject an unapproved path, symlink escape or protected policy edit. Repository commands have no provider, broker or publishing credentials. |
| RUN3 | Feed bounded diagnostics into repair. Freeze and verify every candidate. Checkpoint questions, scope changes and exhausted allowances through existing recovery records. | Preserve a failing candidate and a corrected candidate with fresh passing evidence. Resume saved work after a decision without duplicating effects or resetting spent allowance. |
| RUN4 | Drive a real provider, worker, managed runtime and GitHub publisher through gRPC for an approved change and revision. | Record scoped diffs, quality and behavior evidence, the draft URL, the same PR number with an advanced head, cleanup and every manual intervention. Distinguish first-pass success from demonstrated live repair. |

For the first engineering scenario, add `ceil-div <u64> <u64>` and an integration
test in a new file. Keep these probes outside the editable checkout. First show
that a deterministic candidate using truncating division passes managed quality
but fails acceptance. Then exercise the same objective with the actual provider.
Require fresh verification of the repaired result before publication.

| Arguments | Required result |
| --- | --- |
| `7 3` | `3` |
| `6 3` | `2` |
| `0 5` | `0` |
| `18446744073709551615 2` | `9223372036854775808` |
| `1 0` | Nonzero exit |

### Durable execution and candidate environments

Start OPS1 after RUN1 establishes step identities. Follow the
[task event sequence](docs/technical/architecture/task-events.md) with one
active owner throughout. OPS3 can proceed alongside delivery work after SPEC2
and SPEC3. Complete OPS4 on the final topology.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| OPS1 | Use a transactional outbox and JetStream for coding dispatch and assignment. Keep ownership, generation fences and action permits in PostgreSQL. | A duplicate dispatch, broker outage or supervisor replacement leaves one accepted owner. A broker acknowledgement grants no execution authority. |
| OPS2 | Deliver decisions, reports and cancellation durably. Retain exact bytes or scoped artifact references. Reconcile Pod identity and confirm cleanup before releasing capacity. | Lose an acknowledgement after commit, send stale results after cancellation and deny mismatched artifacts. Retire corresponding HTTP callbacks and polling after equivalent coverage. |
| OPS3 | Regenerate the lock through Ayni after an authorized dependency change. Prepare and independently verify a matching image from the frozen unpublished candidate. Bind it to a linked continuation. | Reject the old image for a changed lock. Preserve the repository default, other tasks' runtimes and prior evidence. Resume failed preparation from the retained candidate. |
| OPS4 | Qualify the Rust workload from source acquisition through build, signing, registry readback and managed checks. Exercise restart, cancellation, forward migration and recovery after migration failure. | Record the release, platform, image digest, enforced isolation, workload limits and cleanup. Prove retained receipts survive upgrade and recovery. |

### Task graphs and PR delivery

DAG1 needs the accepted result from SPEC4 and server-side source preparation.
DAG2 needs durable delivery. DAG3 and DAG4 apply verification and publication
authority to each exact assembled group.

| ID | Deliverable | Evidence required |
| --- | --- | --- |
| DAG1 | Assemble selected accepted results on the server. Check same-repository ancestry and cross-repository compatibility against exact artifacts or commits. | Run a chain without intermediate drafts. Upstream retries cannot change frozen inputs. Report conflicts or create authorized resolution work. Fail incompatible consumers. |
| DAG2 | Schedule ready tasks within capacity and granted allowances. Expose unmet edges, retries and cancellation. | In a diamond, the join runs once after both parents succeed. Failure blocks descendants while unrelated tasks progress. Measure overlapping work on a qualified profile. |
| DAG3 | Support shared, separate and stacked PRs independently of task edges. Run quality and behavior checks on the final assembled source. | Block two individually passing patches that fail together. Re-review changed base inputs before publishing. |
| DAG4 | Resolve publisher authority per workspace and repository. Bind each PR to one destination and retain receipts per external action. | Interrupt the second publication after the first succeeds. Read back the forge before any retry, preserve human edits and verify no duplicate publication. |

## Backend qualification gate

Start new UI work only after a generated client completes every increment and
recovers from interruptions using the API alone. The operator must be able to
discover required inputs, review evidence and resolve blockers without database
queries, log parsing, manual Git assembly or per-task terminal helpers.

- Run the live single-repository change, repair and revision, a dependency change
  with its matching environment, and multi-repository graphs with all PR layouts.
  Exercise partial publication, moving heads and restarts of the client,
  supervisor and control plane.
- Keep local deployment acceptance serial. On an admitted profile demonstrate
  actual task overlap, network isolation, credential separation and resource
  limits. Measure queue age, admission-to-start latency, throughput, step duration,
  backlog, redelivery, token and resource use, cancellation-to-stop time and cleanup.
  Missing profile evidence blocks new UI work.
- Finish with a real change to Orchestrator itself. The proposed rehearsal adds
  `workflow-diagnostic --help` with tested usage output and a successful exit
  without connecting to a server. Take the change through a verified draft PR.
  Record interventions, blocked checks and unsupported combinations.

## Execution capture and debug deployments

Deliver shared process supervision and acknowledged worker telemetry, then collect
all managed container stdout/stderr through the Kubernetes API, expose retained
history in the local debug console, and qualify the complete deployment. Raw logs
are deployment-gated and separate from safe diagnostics. Preserve existing
workflow authority and isolated verifier boundaries; report API rotation/deletion
uncertainty and storage loss explicitly. See the [capture contract](docs/technical/architecture/execution-capture.md).

The capture implementation now includes the shared runner and durable journals,
canonical telemetry/debug APIs, API collector, replay jobs, deployment flag and
local log explorer. Qualification has exercised binary/repeated output, init and
sidecar inventory, failed starts, unrelated-pod exclusion, retained history after
deletion and browser rendering. Full failure/recovery and every real workload
category remain acceptance gates; implementation presence is not completion of
those gates. The implementation is consolidated on the existing development
branch; remaining corrections stay there without creating additional PRs.

Telemetry now bounds outstanding records instead of periodically queueing
duplicates on a healthy stream. Separate log-reader/writer connection reuse removes
per-record and per-page PostgreSQL authentication while preserving commit-safe cursors,
sequence conflict checks and independent workflow connections. Regression tests
cover slow acknowledgements, lost acknowledgements and database disconnection.
The [qualification record](docs/technical/operations/debug-capture-qualification.md)
records passing capture/browser and recovery checks against the singleton
environment, including a preserved 6,070-record backlog draining to zero and
collector restart without replacing its PVC.


## One development environment and Rust tooling

Consolidate local development onto `http://127.0.0.1:5174` and the existing
`ayni-orchestrator-live` Docker Desktop deployment, preserving its data. Rust
owns development orchestration, infrastructure fixtures, generators and checks;
Svelte/TypeScript retains application code and native frontend tests. Remove the
parallel dev/qualification launch paths and supporting-language tooling only
after their meaningful assertions and recovery behavior have replacements.

Deliver Rust tooling, the singleton hot-reload controller with automatic forward
migration redeployment, then legacy removal and the authorized local cutover.
`cargo xtask` now owns development, documentation/security/protocol/Helm checks,
generation, PostgreSQL/JetStream/loopback runners, retained evidence validation,
and serial deployment fixtures. Rust bootstrap binaries replace container shell
implementations. Browser assertions run against the canonical frontend; request
fixtures stay in native frontend tests. A tooling boundary check rejects the
retired Python, shell, and supporting JavaScript launchers.

The published capture/debug/runtime/tooling stack is consolidated in
[PR #294](https://github.com/ayni-oss/orchestrator/pull/294), superseding #289–#293.
Remaining development-environment work stays together on one branch. The Rust
controller owns the retained live deployment, debug collection, pinned local
runtime workers, frontend HMR, and affected-component rebuilds. It rejects mixed
source snapshots, preserves the working backend after compilation errors, checks
migration history before admission is quiesced, and reconnects the gateway after
rollout. Its per-user lock is shared across checkouts.

The authorized local cutover retired the capture namespace trio, old frontends
and gateways, and the ownership-verified dedicated qualification node/network.
The live database, broker, credentials, and PVC identities were preserved through
restart and rollout. Normal startup does not search for or delete environments.
Docker Desktop remains unqualified for NetworkPolicy enforcement. Serial native
acceptance replaces isolated dev stacks; historical M4/M6/M8 closure reports do
not establish current full-product qualification. A real new forward migration
and failure recovery must still be qualified before claiming that full gate;
retained-history preflight and PostgreSQL rejection tests are narrower evidence.

## Acceptance and delivery discipline

- A task needs passing managed Ayni quality and evidence for its requested behavior. Missing/incomplete required evidence is a blocker; no policy weakening to achieve a green result.
- Keep execution, quality, acceptance, cleanup and publication outcomes separate. Expose stage, waiting reason, allowance and permitted next action through the API and, in Alpha 5, through the UI.
- Preserve exact approval, source/runtime/context revisions, retained receipts, ownership fencing and recoverable external effects. PostgreSQL remains authoritative.
- Keep interfaces canonical v1 during alpha. Update source contracts, generated consumers and affected docs together. Check the API inventory, generated bindings and Buf compatibility.
- Use bounded event delivery with backpressure and periodic reconciliation. Large sources/evidence use immutable references; provisional text is not accepted outcome evidence.
- Include causal history, safe traces and resource/usage observations in each slice. Never export credentials or use sampled telemetry as project accounting.
- Run the affected [local Rust, PostgreSQL, JetStream, loopback and deployment checks](docs/technical/operations/local-development.md#validation). Preserve current web checks and report fixture, deployed component, live integration and browser evidence separately. Reintroducing end-to-end CI requires a separate scope and runtime decision.
- Each PR links a milestone, states the observable outcome, records passed/failed/blocked checks and removes superseded active paths only with replacement evidence. Do not create duplicate issue trackers or merge automatically.

## After alpha

- Repository events, including GitHub issues, can initiate a project prompt under explicit trigger policy. Milestone links, schedules and other inputs build on the same origin, deduplication and authority contracts.
- Custom containers require their own execution, verification and support contract.
- Rich project/workspace analytics, broader provider administration, remote tenancy and multi-user access follow defined product journeys.
- Design queue, workspace/provider budgets and dispatch rates for growth; thousands of agents and sustained production capacity require measured load qualification, not a transport claim.
- Automatic merge, deployment and broad business-outcome measurement remain outside alpha.

Ayni's [independent roadmap](https://github.com/ayni-oss/ayni/blob/main/ROADMAP.md)
owns its tool, environment and compatibility evolution. Orchestrator-specific
workflow requirements belong here.
