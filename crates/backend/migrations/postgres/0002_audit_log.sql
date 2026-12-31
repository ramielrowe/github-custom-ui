-- Every change that people make through this deployment. Nothing deletes from it.
create table audit_log (
    id bigint generated always as identity primary key,
    started_at timestamptz not null default now(),
    -- The person on GitHub. The login is the one that they had at the time.
    person_id bigint not null,
    person_login text not null,
    -- Such as `run.cancel`, as in the API.
    action text not null,
    -- `owner/name` in lower case, because GitHub ignores case here.
    repo text not null,
    -- What the action was about, such as the run.
    details jsonb not null,
    -- Null until GitHub has answered. If it stays null, the backend stopped in between, and the change
    -- may or may not have happened.
    finished_at timestamptz,
    -- `done`, or the code of the error. After `github_unavailable` or `internal`, the change may have
    -- happened anyway.
    outcome text,
    -- What the action gave back, such as the ID of a new run.
    result jsonb,
    check ((finished_at is null) = (outcome is null))
);

create index audit_log_started_at on audit_log (started_at);
