-- Uncertain attempts have consumed the write permit. They can still be
-- reconciled while an unrelated publication holds this repository's writer.
DROP INDEX public.workflow_task_publications_one_active;
CREATE UNIQUE INDEX workflow_task_publications_one_active
    ON public.workflow_task_publications (workspace_id, repository)
    WHERE state IN ('claimed', 'prepared', 'creating');

CREATE INDEX workflow_task_publications_pending
    ON public.workflow_task_publications (workspace_id, repository, (COALESCE(lease_until, created_at)), publication_id)
    WHERE state IN ('queued', 'uncertain');
