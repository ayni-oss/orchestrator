use super::{Cli, Error, Result, selection, v1};
use serde_json::{Value, json};

const RECORD: &str = "RecordTaskRecovery";
const CONFIRM: &str = "ConfirmTaskRecovery";

async fn history(c: &Cli) -> Result<v1::ListTaskRecoveryResponse> {
    let target = selection(c)?;
    let mut request = v1::ListTaskRecoveryRequest {
        workspace_id: target.workspace_id,
        project_id: target.project_id,
        conversation_id: target.conversation_id,
        task_id: target.task_id,
        attempt_id: target.attempt_id,
        limit: 32,
        after_id: String::new(),
    };
    let mut records = v1::ListTaskRecoveryResponse::default();
    loop {
        let page = c
            .workflow()
            .list_task_recovery(request.clone())
            .await?
            .into_inner();
        records.records.extend(page.records);
        records.confirmations.extend(page.confirmations);
        records.question_answers.extend(page.question_answers);
        if page.next_after_id.is_empty() {
            return Ok(records);
        }
        if page.next_after_id <= request.after_id {
            return Err(Error::invalid("Recovery pagination did not advance."));
        }
        request.after_id = page.next_after_id;
    }
}

pub(super) async fn list(c: &Cli) -> Result<Value> {
    let records = history(c).await?;
    let mut request = v1::ListTaskFeedbackRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        limit: 32,
        after_id: String::new(),
    };
    let feedback = loop {
        let page = c
            .workflow()
            .list_task_feedback(request.clone())
            .await?
            .into_inner();
        let item = page
            .feedback
            .into_iter()
            .find(|f| f.task_id == c.state.task && f.attempt_id == c.state.attempt);
        if item.is_some() || page.next_after_id.is_empty() {
            break item;
        }
        if page.next_after_id <= request.after_id {
            return Err(Error::invalid("Feedback pagination did not advance."));
        }
        request.after_id = page.next_after_id;
    };
    Ok(json!({"feedback":feedback,"recovery":records}))
}

fn required(c: &Cli, name: &str) -> Result<String> {
    c.args
        .get(name)
        .map(str::to_owned)
        .ok_or_else(|| Error::usage(format!("Missing --{name}")))
}

fn request(c: &Cli) -> Result<v1::RecordTaskRecoveryRequest> {
    use v1::record_task_recovery_request::Content;
    let target = selection(c)?;
    let content = if c.args.cmd == "recovery answer" {
        Content::Answer(v1::TaskAnswer {
            question_id: required(c, "question")?,
            text: required(c, "answer")?,
        })
    } else {
        let action = required(c, "action")?;
        if !matches!(
            action.as_str(),
            "continue" | "repair_quality" | "replace_attempt"
        ) {
            return Err(Error::usage(
                "Use --action continue, repair_quality or replace_attempt.",
            ));
        }
        let additional_seconds = c.args.number("seconds", 0)?;
        let additional_tokens = c.args.number("tokens", 0)?;
        if !(1..=86400).contains(&additional_seconds)
            || !(1..=1_000_000).contains(&additional_tokens)
        {
            return Err(Error::usage(
                "Specify --seconds 1..86400 and --tokens 1..1000000.",
            ));
        }
        Content::Proposal(v1::TaskRecoveryProposal {
            feedback_id: required(c, "feedback")?,
            explanation: required(c, "reason")?,
            action,
            additional_seconds,
            additional_tokens,
            ..Default::default()
        })
    };
    Ok(v1::RecordTaskRecoveryRequest {
        workspace_id: target.workspace_id,
        project_id: target.project_id,
        conversation_id: target.conversation_id,
        task_id: target.task_id,
        attempt_id: target.attempt_id,
        idempotency_key: Cli::key(),
        content: Some(content),
    })
}

pub(super) async fn record(c: &mut Cli) -> Result<Value> {
    let req = match c.pending(RECORD)? {
        Some(req) => req,
        None => request(c)?,
    };
    c.begin(RECORD, &req)?;
    let record = c
        .workflow()
        .record_task_recovery(req)
        .await?
        .into_inner()
        .record
        .ok_or_else(|| Error::invalid("Missing recovery record."))?;
    c.finish(RECORD)?;
    Ok(json!({"record":record,"next":"Review the saved recovery request. No new run has started."}))
}

fn review(
    history: &v1::ListTaskRecoveryResponse,
    proposal_id: &str,
    acknowledge: bool,
) -> Result<Value> {
    use v1::task_recovery_record::Content;
    let record = history
        .records
        .iter()
        .find(|r| r.id == proposal_id)
        .ok_or_else(|| Error::usage("No matching recovery proposal. See recovery list."))?;
    let Some(Content::Proposal(proposal)) = &record.content else {
        return Err(Error::usage("Select a proposal with --proposal."));
    };
    let evidence = proposal
        .evidence
        .as_ref()
        .ok_or_else(|| Error::invalid("Missing saved evidence."))?;
    if evidence.provider_uncertain && !acknowledge {
        return Err(Error::blocked(
            "The prior request may have incurred charges. Review recovery list and pass --acknowledge-uncertainty to acknowledge possible charges.",
        ));
    }
    if history.records.iter().any(|r| {
        r.kind == "question"
            && !history.question_answers.iter().any(
                |a| matches!(&a.content,Some(Content::Answer(answer)) if answer.question_id==r.id),
            )
    }) {
        return Err(Error::blocked(
            "Answer outstanding questions before confirming recovery.",
        ));
    }
    Ok(json!({"proposal":record,"answers":history.question_answers,
        "acknowledgeProviderUncertainty":acknowledge,
        "effect":"Start a linked execution with the proposed additional allowance. Model calls may incur charges."}))
}

pub(super) async fn confirm(c: &mut Cli) -> Result<Value> {
    if let Some(req) = c.pending(CONFIRM)? {
        return submit(c, req).await;
    }
    let proposal_id = required(c, "proposal")?;
    let acknowledge_provider_uncertainty = c.args.flag("acknowledge-uncertainty");
    let records = history(c).await?;
    let preview = review(&records, &proposal_id, acknowledge_provider_uncertainty)?;
    if !c.approve("recovery confirm", &preview)? {
        return c.preview("recovery confirm", &preview);
    }
    let proposal = records
        .records
        .iter()
        .find(|r| r.id == proposal_id)
        .ok_or_else(|| Error::conflict("Recovery proposal unavailable."))?;
    let req = v1::ConfirmTaskRecoveryRequest {
        workspace_id: c.state.workspace.clone(),
        project_id: c.state.project.clone(),
        conversation_id: c.state.conversation.clone(),
        task_id: c.state.task.clone(),
        proposal_id,
        proposal_digest: proposal.content_digest.clone(),
        acknowledge_provider_uncertainty,
        idempotency_key: Cli::key(),
    };
    submit(c, req).await
}

async fn submit(c: &mut Cli, req: v1::ConfirmTaskRecoveryRequest) -> Result<Value> {
    c.begin(CONFIRM, &req)?;
    let confirmation = c
        .workflow()
        .confirm_task_recovery(req)
        .await?
        .into_inner()
        .confirmation
        .ok_or_else(|| Error::invalid("Missing recovery confirmation."))?;
    c.state.attempt.clone_from(&confirmation.attempt_id);
    c.finish(CONFIRM)?;
    Ok(json!({"confirmation":confirmation,"next":"Use watch to follow the new attempt."}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_needs_exact_proposal_and_explicit_uncertainty_acknowledgement() {
        use v1::task_recovery_record::Content;
        let history = v1::ListTaskRecoveryResponse {
            records: vec![v1::TaskRecoveryRecord {
                id: "selected".into(),
                content: Some(Content::Proposal(v1::TaskRecoveryProposal {
                    evidence: Some(v1::TaskSavedEvidence {
                        provider_uncertain: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(review(&history, "other", true).is_err());
        assert!(review(&history, "selected", false).is_err());
        assert!(review(&history, "selected", true).is_ok());
    }
}
