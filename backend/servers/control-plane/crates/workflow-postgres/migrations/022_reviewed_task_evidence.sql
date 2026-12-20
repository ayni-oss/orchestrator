-- An execution segment produces at most one verifier report. A correction always
-- creates a new attempt and never overwrites the failed candidate's evidence.
CREATE TABLE public.workflow_candidate_reports (
    attempt_id text PRIMARY KEY REFERENCES public.workflow_task_runs(attempt_id),
    candidate_digest text NOT NULL CHECK (octet_length(candidate_digest) = 71),
    report bytea NOT NULL CHECK (octet_length(report) BETWEEN 1 AND 65536),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE public.workflow_candidate_decisions (
    attempt_id text NOT NULL REFERENCES public.workflow_candidate_reports(attempt_id),
    criterion text NOT NULL CHECK (octet_length(criterion) BETWEEN 1 AND 64),
    idempotency_key text NOT NULL,
    approved boolean NOT NULL,
    reason text NOT NULL CHECK (octet_length(reason) BETWEEN 1 AND 2048),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (attempt_id,criterion),
    UNIQUE (attempt_id,idempotency_key)
);

ALTER TABLE public.workflow_task_feedback DROP CONSTRAINT workflow_task_feedback_safe_reason_check;
ALTER TABLE public.workflow_task_feedback ADD CONSTRAINT workflow_task_feedback_safe_reason_check
    CHECK (safe_reason IN ('execution_failed', 'execution_interrupted', 'provider_uncertain', 'execution_deadline_exceeded', 'quality_failed', 'quality_blocked', 'quality_interrupted','behavior_failed'));
