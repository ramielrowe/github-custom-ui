-- The same tables as in `migrations/postgres`, whose comments explain the columns. Both folders have the
-- same numbers from here on, and a test compares the tables.
--
-- Times are text in the one format that the backend writes, which sorts by time. So there are no defaults
-- for them: SQLite would write another format. JSON is text too.
create table github_app (
    -- Not the primary key, because SQLite would ignore the default then and count up.
    only_one integer not null unique default 1 check (only_one = 1),
    id integer not null unique,
    slug text not null,
    client_id text not null,
    client_secret blob not null,
    private_key blob not null,
    webhook_secret blob,
    organization text not null,
    organization_id integer not null,
    installed integer not null default 0 check (installed in (0, 1)),
    created_at text not null,
    webhooks_checked_at text not null
) strict;

create table sessions (
    id_hash blob not null primary key,
    app_id integer not null references github_app (id) on delete cascade,
    content blob not null,
    access_expires_at text,
    created_at text not null,
    expires_at text not null,
    checked_at text not null,
    next_check_at text not null
) strict;

create index sessions_expires_at on sessions (expires_at);

create table audit_log (
    id integer not null primary key autoincrement,
    started_at text not null,
    person_id integer not null,
    person_login text not null,
    action text not null,
    repo text not null,
    details text not null check (json_valid(details)),
    finished_at text,
    outcome text,
    result text check (json_valid(result)),
    check ((finished_at is null) = (outcome is null))
) strict;

create index audit_log_started_at on audit_log (started_at);

create table approvals (
    id integer not null primary key autoincrement,
    repo_id integer not null,
    repo_owner text not null,
    repo_name text not null,
    environment text not null,
    environment_key text not null,
    sha text not null,
    state text not null default 'requested' check (
        state in ('requested', 'approved', 'rejected', 'cancelled', 'deploying', 'done')
    ),
    outcome text check (outcome in ('success', 'failure', 'cancelled')),
    comment text,
    requested_by_id integer not null,
    requested_by_login text not null,
    requested_by_avatar text not null,
    requested_at text not null,
    updated_at text not null,
    decided_by_id integer,
    decided_by_login text,
    decided_by_avatar text,
    decided_at text,
    decision_comment text,
    workflow text,
    branch text,
    run_id integer unique,
    checked_at text,
    checked_with text,
    check ((decided_at is null) = (decided_by_id is null)),
    check (state not in ('approved', 'rejected', 'deploying', 'done') or decided_at is not null),
    check (run_id is null or state in ('approved', 'deploying', 'done')),
    check (state <> 'deploying' or checked_at is not null),
    check (outcome is null or state = 'done')
) strict;

create index approvals_repo on approvals (repo_id, id);
create index approvals_active on approvals (repo_id) where state in ('approved', 'deploying');
create unique index approvals_waiting on approvals (repo_id, environment_key, sha)
    where state = 'requested';
