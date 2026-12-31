-- Requests to deploy, and what became of them. Nothing deletes from it.
create table approvals (
    id bigint generated always as identity primary key,
    -- Stays the same when the repo gets another name. The name is the one that it had at the time.
    repo_id bigint not null,
    repo_owner text not null,
    repo_name text not null,
    environment text not null,
    sha text not null,
    -- As in the API. `approved` with no run means that GitHub has not answered yet.
    state text not null default 'requested' check (
        state in ('requested', 'approved', 'rejected', 'cancelled', 'deploying', 'done')
    ),
    -- Only with `done`. Null then means that nobody knows, because the run was deleted.
    outcome text check (outcome in ('success', 'failure', 'cancelled')),
    comment text,
    requested_by_id bigint not null,
    requested_by_login text not null,
    requested_by_avatar text not null,
    requested_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    -- Who approved or rejected it.
    decided_by_id bigint,
    decided_by_login text,
    decided_by_avatar text,
    decided_at timestamptz,
    decision_comment text,
    -- What was approved: this workflow file, on this branch. A job of anything else is refused.
    workflow text,
    branch text,
    -- The one run that may use the approval, in its first attempt.
    run_id bigint unique,
    -- When the deploy job asked, and the ID of the token that it asked with.
    checked_at timestamptz,
    checked_with text,
    check ((decided_at is null) = (decided_by_id is null)),
    check (state not in ('approved', 'rejected', 'deploying', 'done') or decided_at is not null),
    check (run_id is null or state in ('approved', 'deploying', 'done')),
    check (state <> 'deploying' or checked_at is not null),
    check (outcome is null or state = 'done')
);

create index approvals_repo on approvals (repo_id, id);
create index approvals_active on approvals (repo_id) where state in ('approved', 'deploying');

-- Asking twice for the same thing would only make two people approve it.
create unique index approvals_waiting on approvals (repo_id, lower(environment), sha)
    where state = 'requested';
