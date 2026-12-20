-- The catalog grant may disappear. The reviewed source identity and citations remain.
CREATE TABLE public.workflow_research_snapshots (
    turn_id text PRIMARY KEY REFERENCES public.workflow_turns(id) DEFERRABLE INITIALLY DEFERRED,
    snapshot bytea NOT NULL CHECK (octet_length(snapshot) BETWEEN 1 AND 4096)
);

CREATE TABLE public.workflow_research_reads (
    turn_id text NOT NULL REFERENCES public.workflow_research_snapshots(turn_id),
    invocation_id text NOT NULL CHECK (octet_length(invocation_id) BETWEEN 1 AND 128),
    tool text NOT NULL CHECK (tool IN ('list_repository_files', 'read_repository_file', 'search_repository')),
    input_digest text NOT NULL CHECK (octet_length(input_digest)=71),
    output_digest text NOT NULL CHECK (octet_length(output_digest)=71),
    citation bytea NOT NULL CHECK (octet_length(citation) BETWEEN 1 AND 8192),
    PRIMARY KEY (turn_id, invocation_id)
);
