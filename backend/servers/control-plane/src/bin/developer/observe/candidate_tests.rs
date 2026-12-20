use super::*;
use ayni_orchestrator_events::task_execution::digest as hash;

#[test]
fn step_pages_must_advance_in_order_and_point_to_their_last_record() -> Result<()> {
    let mut page = v1::ListTaskStepsResponse {
        steps: vec![v1::TaskStep {
            sequence: 3,
            ..Default::default()
        }],
        next_after_sequence: 3,
    };
    check_page(&page, 2, 1)?;
    assert!(check_page(&page, 1, 1).is_err());
    page.next_after_sequence = 2;
    assert!(check_page(&page, 2, 1).is_err());
    page.next_after_sequence = 0;
    check_page(&page, 2, 1)?;
    Ok(())
}

#[test]
fn decisions_require_the_named_pending_judgment_and_matching_quality() -> Result<()> {
    let spec = v1::PlanTaskSpecification {
        engineering: Some(v1::EngineeringGrant {
            commands: vec!["cargo-test".into()],
            checks: vec![v1::BehaviorProbe {
                id: "rounded".into(),
                expected_stdout: "output".into(),
                expect_success: true,
                ..Default::default()
            }],
            ..Default::default()
        }),
        judgment_ids: vec!["names".into()],
        acceptance_criteria: vec!["Round 2.5 to 3".into(), "Review function names".into()],
        ..Default::default()
    };
    let run = v1::TaskAttempt {
        quality_digest: hash(b"quality"),
        state: "completed".into(),
        patch: "patch".into(),
        quality: Some(v1::TaskQualityOutcome {
            state: "passed".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut ev = Evidence {
        candidate_digest: hash(b"candidate"),
        quality_digest: run.quality_digest.clone(),
        checks: ["cargo-test", "rounded"]
            .map(|s| v1::IndependentCheckResult {
                id: s.into(),
                state: "passed".into(),
                exit_code: Some(0),
                stdout_digest: hash(b"output"),
            })
            .to_vec(),
        pending_judgments: vec!["names".into()],
        ..Default::default()
    };
    validate(&run, &spec, &ev)?;
    assert_eq!(criterion(&spec, &ev, "names")?, "Review function names");
    assert!(criterion(&spec, &ev, "rounded").is_err());
    assert!(checks_passed(&run, &ev));
    ev.accepted = true;
    ev.acceptance_digest = hash(b"receipt");
    assert!(validate(&run, &spec, &ev).is_err());
    ev.pending_judgments.clear();
    ev.decisions.push(v1::CandidateDecision {
        id: "names".into(),
        approved: true,
        reason: "Names are clear".into(),
    });
    validate(&run, &spec, &ev)?;
    assert!(criterion(&spec, &ev, "names").is_err());
    ev.checks.reverse();
    assert!(validate(&run, &spec, &ev).is_err());
    ev.checks.reverse();
    ev.checks[1].state = "failed".into();
    assert!(validate(&run, &spec, &ev).is_err());
    ev.checks[1].state = "passed".into();
    ev.quality_digest = hash(b"different");
    assert!(validate(&run, &spec, &ev).is_err());
    Ok(())
}
