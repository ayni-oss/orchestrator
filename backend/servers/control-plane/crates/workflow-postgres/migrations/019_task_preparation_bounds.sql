-- A 32-task plan can freeze up to 31 upstream selections in one attempt.
ALTER TABLE public.workflow_task_attempts
    DROP CONSTRAINT workflow_task_attempts_inputs_check,
    ADD CONSTRAINT workflow_task_attempts_inputs_check
        CHECK (octet_length(inputs) BETWEEN 1 AND 16384);

-- A blocked receipt also carries unresolved inputs from a plan of up to 32 KiB.
ALTER TABLE public.workflow_task_preparations
    DROP CONSTRAINT workflow_task_preparations_result_check,
    ADD CONSTRAINT workflow_task_preparations_result_check
        CHECK (octet_length(result) BETWEEN 1 AND 65536);
