//! Candidate observations are read from the selected attempt. A human verdict
//! is scoped to one pending criterion and cannot replace an executable check.
use super::{Cli, Error, Result, attempt, evidence, selection, v1};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const RECORD: &str = "RecordCandidateDecision";
type Evidence = v1::GetCandidateEvidenceResponse;

pub(super) async fn steps(c: &Cli) -> Result<Value> {
    let selected = selection(c)?;
    let after = c.args.number("after", 0)?;
    let limit = c.args.number("limit", 20)?;
    if !(1..=64).contains(&limit) {
        return Err(Error::usage("Use --limit between 1 and 64."));
    }
    let page = c
        .workflow()
        .list_task_steps(v1::ListTaskStepsRequest {
            attempt: Some(selected.clone()),
            after_sequence: after,
            limit,
        })
        .await?
        .into_inner();
    check_page(&page, after, limit)?;
    Ok(
        json!({"attemptId":selected.attempt_id,"steps":page.steps,"nextAfterSequence":page.next_after_sequence}),
    )
}

fn check_page(page: &v1::ListTaskStepsResponse, after: u32, limit: u32) -> Result<()> {
    let mut last = after;
    for step in &page.steps {
        if last.checked_add(1) != Some(step.sequence) {
            return Err(Error::invalid(
                "The server returned a gap in the attempt history.",
            ));
        }
        last = step.sequence;
    }
    if page.steps.len() > limit as usize
        || (page.next_after_sequence != 0 && (page.next_after_sequence != last || last == after))
    {
        return Err(Error::invalid(
            "The server returned an invalid history page.",
        ));
    }
    Ok(())
}

pub(super) async fn fetch(
    c: &Cli,
    run: &v1::TaskAttempt,
    spec: &v1::PlanTaskSpecification,
) -> Result<Evidence> {
    let ev = c
        .workflow()
        .get_candidate_evidence(v1::GetCandidateEvidenceRequest {
            attempt: Some(selection(c)?),
        })
        .await?
        .into_inner();
    validate(run, spec, &ev)?;
    Ok(ev)
}

pub(super) fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn validate(run: &v1::TaskAttempt, spec: &v1::PlanTaskSpecification, ev: &Evidence) -> Result<()> {
    let grant = spec
        .engineering
        .as_ref()
        .ok_or_else(|| Error::blocked("The approved task has no independent checks."))?;
    if run.quality.is_none()
        || run.quality_digest != ev.quality_digest
        || !digest(&ev.quality_digest)
        || !digest(&ev.candidate_digest)
    {
        return Err(Error::conflict(
            "Candidate evidence does not match the selected attempt.",
        ));
    }
    let ids = grant
        .commands
        .iter()
        .chain(grant.checks.iter().map(|p| &p.id));
    if !ev.checks.is_empty() && !ids.eq(ev.checks.iter().map(|p| &p.id)) {
        return Err(Error::conflict(
            "The reported checks differ from the approved plan.",
        ));
    }
    let planned = spec.judgment_ids.iter().collect::<BTreeSet<_>>();
    let reported = ev
        .pending_judgments
        .iter()
        .chain(ev.decisions.iter().map(|d| &d.id))
        .collect::<BTreeSet<_>>();
    if reported != planned || reported.len() != ev.pending_judgments.len() + ev.decisions.len() {
        return Err(Error::conflict(
            "The judgment criteria differ from the approved plan.",
        ));
    }
    if ev.accepted
        && (!checks_passed(run, ev)
            || !ev.pending_judgments.is_empty()
            || ev.decisions.iter().any(|d| !d.approved)
            || !digest(&ev.acceptance_digest))
    {
        return Err(Error::conflict(
            "The acceptance receipt is incomplete or inconsistent.",
        ));
    }
    Ok(())
}

fn checks_passed(run: &v1::TaskAttempt, ev: &Evidence) -> bool {
    run.state == "completed"
        && !run.patch.is_empty()
        && run.quality.as_ref().is_some_and(|q| q.state == "passed")
        && !ev.checks.is_empty()
        && ev
            .checks
            .iter()
            .all(|p| p.state == "passed" && p.exit_code.is_some() && digest(&p.stdout_digest))
}

pub(super) fn summary(ev: &Evidence) -> Value {
    let decisions = ev
        .decisions
        .iter()
        .map(|d| json!({"id":d.id,"approved":d.approved,"reason":d.reason}))
        .collect::<Vec<_>>();
    json!({"candidateDigest":ev.candidate_digest,"qualityDigest":ev.quality_digest,"accepted":ev.accepted,
        "checks":ev.checks,"decisions":decisions,"pendingJudgments":ev.pending_judgments,"acceptanceDigest":ev.acceptance_digest})
}

fn decision(c: &Cli) -> Result<(String, v1::CandidateDecision)> {
    let required = |name: &str| {
        c.args
            .get(name)
            .ok_or_else(|| Error::usage(format!("Missing --{name}.")))
    };
    let approved = match required("verdict")? {
        "approve" => true,
        "reject" => false,
        _ => return Err(Error::usage("Use --verdict approve or reject.")),
    };
    let reason = required("reason")?;
    if reason.trim().is_empty() || reason.len() > 2048 {
        return Err(Error::usage(
            "Provide one --criterion ID and a nonempty --reason up to 2048 bytes.",
        ));
    }
    let hash = required("candidate")?;
    if !digest(hash) {
        return Err(Error::usage("Copy --candidate from the evidence report."));
    }
    Ok((
        hash.into(),
        v1::CandidateDecision {
            id: required("criterion")?.into(),
            approved,
            reason: reason.into(),
        },
    ))
}

fn criterion<'a>(spec: &'a v1::PlanTaskSpecification, ev: &Evidence, id: &str) -> Result<&'a str> {
    if !ev.pending_judgments.iter().any(|p| p == id) {
        return Err(Error::blocked(
            "Only a pending human judgment can receive a verdict.",
        ));
    }
    let offset = spec
        .engineering
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing engineering grant."))?
        .checks
        .len();
    let index = spec
        .judgment_ids
        .iter()
        .position(|p| p == id)
        .ok_or_else(|| Error::conflict("Criterion not found in the approved task."))?;
    spec.acceptance_criteria
        .get(offset + index)
        .map(String::as_str)
        .ok_or_else(|| Error::invalid("Missing criterion text."))
}

pub(super) async fn require_current(
    c: &Cli,
    run: &v1::TaskAttempt,
    task: &v1::AdmittedTask,
) -> Result<()> {
    let snapshot = c
        .workflow()
        .get_plan_run(v1::GetPlanRunRequest {
            workspace_id: task.workspace_id.clone(),
            project_id: task.project_id.clone(),
            conversation_id: task.conversation_id.clone(),
            plan_id: task.plan_id.clone(),
        })
        .await?
        .into_inner()
        .run
        .ok_or_else(|| Error::blocked("The current plan is unavailable."))?;
    if snapshot.workspace_id != task.workspace_id
        || snapshot.project_id != task.project_id
        || snapshot.conversation_id != task.conversation_id
        || snapshot.plan_id != task.plan_id
        || snapshot.version_id != task.version_id
        || snapshot.approval_id != task.approval_id
        || !snapshot.tasks.iter().any(|t| {
            t.task_id == run.task_id
                && t.attempt_id == run.attempt_id
                && t.quality_digest == run.quality_digest
                && t.patch_digest == run.patch_digest
        })
    {
        return Err(Error::conflict(
            "The candidate is no longer current. Refresh status and inspect the new evidence.",
        ));
    }
    Ok(())
}

pub(super) async fn decide(c: &mut Cli) -> Result<Value> {
    if let Some(request) = c.pending(RECORD)? {
        return record(c, request).await;
    }
    let (candidate, decision) = decision(c)?;
    let target = selection(c)?;
    let run = attempt(c).await?;
    evidence::check_bytes(&run)?;
    let task = evidence::admitted(c, &run).await?;
    require_current(c, &run, &task).await?;
    let spec = task
        .specification
        .ok_or_else(|| Error::invalid("Missing task specification."))?;
    let ev = fetch(c, &run, &spec).await?;
    if candidate != ev.candidate_digest {
        return Err(Error::conflict(
            "Candidate changed. Inspect evidence and use its current digest.",
        ));
    }
    if !checks_passed(&run, &ev) {
        return Err(Error::blocked(
            "A completed patch with passing managed and independent checks is required.",
        ));
    }
    let text = criterion(&spec, &ev, &decision.id)?;
    let preview = json!({"attempt":target,"criterion":decision.id,"description":text,
        "verdict":if decision.approved{"approve"}else{"reject"},"reason":decision.reason,
        "sourceCommit":run.source_commit,"patchDigest":run.patch_digest,"patch":run.patch,
        "acceptance":summary(&ev),"effect":"Record one final judgment for this candidate. Publication requires a separate approval."});
    if !c.approve("decide", &preview)? {
        return c.preview("decide", &preview);
    }
    let request = v1::RecordCandidateDecisionRequest {
        attempt: Some(target),
        candidate_digest: candidate,
        decision: Some(decision),
        idempotency_key: Cli::key(),
    };
    record(c, request).await
}

async fn record(c: &mut Cli, request: v1::RecordCandidateDecisionRequest) -> Result<Value> {
    c.begin(RECORD, &request)?;
    let response = c
        .workflow()
        .record_candidate_decision(request.clone())
        .await?
        .into_inner();
    if response.candidate_digest != request.candidate_digest
        || response.decision != request.decision
    {
        return Err(Error::invalid(
            "Judgment confirmation differs from the submitted decision.",
        ));
    }
    c.finish(RECORD)?;
    Ok(
        json!({"candidateDigest":response.candidate_digest,"decision":response.decision,
        "verdict":if response.decision.as_ref().is_some_and(|d|d.approved){"approve"}else{"reject"},
        "next":"Use evidence to check the retained acceptance outcome."}),
    )
}

#[cfg(test)]
#[path = "candidate_tests.rs"]
mod tests;
