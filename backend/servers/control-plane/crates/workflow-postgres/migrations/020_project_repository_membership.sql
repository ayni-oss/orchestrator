-- An attachment is a current grant. Receipts and frozen attempts have their own history.
ALTER TABLE public.workflow_project_repositories
    ADD CONSTRAINT workflow_project_repositories_membership_fkey
    FOREIGN KEY (workspace_id, repository_id)
    REFERENCES public.workflow_workspace_repositories (workspace_id, repository_id)
    ON DELETE CASCADE NOT VALID;

-- Retire only grants whose workspace no longer makes the repository available.
DELETE FROM public.workflow_project_repositories AS attachment
WHERE NOT EXISTS (
    SELECT 1 FROM public.workflow_workspace_repositories AS membership
    WHERE membership.workspace_id = attachment.workspace_id
      AND membership.repository_id = attachment.repository_id
);

ALTER TABLE public.workflow_project_repositories
    VALIDATE CONSTRAINT workflow_project_repositories_membership_fkey;
