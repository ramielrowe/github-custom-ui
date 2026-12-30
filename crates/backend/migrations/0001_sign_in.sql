-- The columns of type bytea hold encrypted text, except id_hash. The key is not in the database.

-- The one GitHub App that this deployment uses.
create table github_app (
    only_one boolean primary key default true check (only_one),
    id bigint not null unique,
    slug text not null,
    client_id text not null,
    client_secret bytea not null,
    private_key bytea not null,
    webhook_secret bytea,
    organization text not null,
    organization_id bigint not null,
    installed boolean not null default false,
    created_at timestamptz not null default now()
);

create table sessions (
    -- SHA-256 of the cookie, so that a copy of this table does not let anyone in.
    id_hash bytea primary key,
    app_id bigint not null references github_app (id) on delete cascade,
    -- The person and their tokens. They are together, so that nobody can swap one of them.
    content bytea not null,
    -- Null when GitHub gave a token that does not expire.
    access_expires_at timestamptz,
    created_at timestamptz not null default now(),
    expires_at timestamptz not null,
    -- When GitHub last said that the person may use this deployment.
    checked_at timestamptz not null default now(),
    -- When to ask again. It is sooner after GitHub gave no answer.
    next_check_at timestamptz not null
);

create index sessions_expires_at on sessions (expires_at);
