//! A review binds the requested signing identity. Only the publisher's retained
//! receipt can show that GitHub has actually signed the commit.
use super::{Error, Result, candidate, v1};
use ayni_orchestrator_control_plane::publication_review::Frozen;
use ayni_orchestrator_events::task_publication::{PublicationCommand, base_branch, oid};
use serde_json::{Value, json};

fn valid_bot(login: &str, user_id: &str) -> bool {
    login.strip_suffix("[bot]").is_some_and(|slug| {
        !slug.is_empty()
            && slug.len() <= 100
            && slug
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    }) && user_id
        .parse::<u64>()
        .is_ok_and(|id| id > 0 && id.to_string() == user_id)
}

pub(super) fn review(frozen: &Frozen, ev: &v1::GetCandidateEvidenceResponse) -> Result<Value> {
    let request = &frozen.request;
    let login = &frozen.author_name;
    let email = &frozen.author_email;
    let (id, _) = email.split_once('+').unwrap_or_default();
    let command = PublicationCommand {
        title: frozen.title.clone(),
        author_name: login.clone(),
        author_email: email.clone(),
        ..Default::default()
    };
    if !valid_bot(login, id)
        || *email != format!("{id}+{login}@users.noreply.github.com")
        || frozen.commit_message != command.signed_message()
        || !candidate::digest(&request.expected_publication_digest)
    {
        return Err(Error::blocked(
            "The server did not return a signed GitHub App review with matching DCO sign-off. Check publication bindings or export the diff and evidence for maintainer review.",
        ));
    }
    if !ev.accepted
        || !candidate::digest(&ev.acceptance_digest)
        || request.expected_quality_digest != ev.quality_digest
        || !frozen.body.ends_with(&format!(
            "\nIndependent acceptance: `{}`\n\n<!-- ayni-publication:{} -->",
            ev.acceptance_digest, request.attempt_id
        ))
    {
        return Err(Error::conflict(
            "The publication review is missing the exact acceptance receipt.",
        ));
    }
    Ok(
        json!({"required":true,"provider":"github-app","botLogin":login,"botUserId":id,"email":email,
        "publicationDigest":request.expected_publication_digest}),
    )
}

pub(super) fn destination(
    frozen: &Frozen,
    run: &v1::TaskAttempt,
    spec: &v1::PlanTaskSpecification,
) -> Result<()> {
    let (branch_id, base) = match &run.revision_target {
        Some(target) => (target.publication_id.as_str(), target.base_branch.clone()),
        None => (
            run.attempt_id.as_str(),
            base_branch(&spec.source_ref)
                .ok_or_else(|| Error::invalid("Invalid source branch."))?,
        ),
    };
    if frozen.repository != spec.repository
        || frozen.source_ref != spec.source_ref
        || frozen.base_branch != base
        || frozen.branch != format!("task/{branch_id}")
    {
        return Err(Error::conflict(
            "Publication destination differs from the approved task.",
        ));
    }
    Ok(())
}

pub(super) fn receipt(run: &v1::TaskAttempt) -> Result<Value> {
    let Some(p) = &run.publication else {
        return Ok(Value::Null);
    };
    let login = &p.verified_bot_login;
    let id = &p.verified_bot_user_id;
    let verified = !login.is_empty() || !id.is_empty();
    if p.attempt_id != run.attempt_id
        || p.patch_digest != run.patch_digest
        || p.quality_digest != run.quality_digest
        || (verified && (!valid_bot(login, id) || !oid(&p.commit_sha) || !oid(&p.tree_sha)))
    {
        return Err(Error::conflict(
            "The publication receipt does not match the retained attempt.",
        ));
    }
    Ok(json!({"signatureVerified":verified,"publication":p}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ayni_orchestrator_events::task_execution::digest;

    #[test]
    fn only_a_signed_app_and_exact_acceptance_enable_publication() -> Result<()> {
        let mut ev = v1::GetCandidateEvidenceResponse {
            accepted: true,
            acceptance_digest: digest(b"acceptance"),
            quality_digest: digest(b"quality"),
            ..Default::default()
        };
        let mut f=Frozen{
            request:v1::StartTaskPublicationRequest{
                attempt_id:"a".into(),
                expected_quality_digest:ev.quality_digest.clone(),
                expected_publication_digest:digest(b"publication"),..Default::default()
            },
            repository:"https://github.com/ayni-oss/ayni.git".into(),
            source_ref:"refs/heads/main".into(),source_commit:"a".repeat(40),
            branch:"task/a".into(),base_branch:"main".into(),existing_pr_number:None,
            title:"fix: round up".into(),
            body:format!("Checks passed.\nIndependent acceptance: `{}`\n\n<!-- ayni-publication:a -->",ev.acceptance_digest),
            author_name:"test-app[bot]".into(),author_email:"482+test-app[bot]@users.noreply.github.com".into(),
            commit_message:"fix: round up\n\nSigned-off-by: test-app[bot] <482+test-app[bot]@users.noreply.github.com>\nai-generated: true\n".into(),
        };
        assert_eq!(review(&f, &ev)?["botUserId"], "482");
        let run = v1::TaskAttempt {
            attempt_id: "a".into(),
            ..Default::default()
        };
        let spec = v1::PlanTaskSpecification {
            source_ref: f.source_ref.clone(),
            repository: f.repository.clone(),
            ..Default::default()
        };
        destination(&f, &run, &spec)?;
        f.branch = "task/b".into();
        assert!(destination(&f, &run, &spec).is_err());
        ev.accepted = false;
        assert!(review(&f, &ev).is_err());
        ev.accepted = true;
        let mut stale = f.clone();
        stale.body.replace_range(.., "Other receipt");
        assert!(review(&stale, &ev).is_err());
        let mut unsigned = f.clone();
        unsigned.request.expected_publication_digest.clear();
        assert!(review(&unsigned, &ev).is_err());
        let mut bad = f.clone();
        bad.commit_message.push_str("edited");
        assert!(review(&bad, &ev).is_err());
        f.author_email = "human@example.org".into();
        assert!(review(&f, &ev).is_err());
        Ok(())
    }

    #[test]
    fn signed_receipts_require_the_exact_attempt_and_verified_objects() -> Result<()> {
        let mut run = v1::TaskAttempt {
            attempt_id: "a".into(),
            ..Default::default()
        };
        let mut p = v1::TaskPublication {
            attempt_id: "a".into(),
            ..Default::default()
        };
        run.publication = Some(p.clone());
        assert_eq!(receipt(&run)?["signatureVerified"], false);
        p.verified_bot_login = "test-app[bot]".into();
        p.verified_bot_user_id = "482".into();
        run.publication = Some(p.clone());
        assert!(receipt(&run).is_err());
        p.commit_sha = "a".repeat(40);
        p.tree_sha = "b".repeat(40);
        run.publication = Some(p);
        assert_eq!(receipt(&run)?["signatureVerified"], true);
        run.attempt_id = "b".into();
        assert!(receipt(&run).is_err());
        Ok(())
    }
}
