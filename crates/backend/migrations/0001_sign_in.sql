-- The columns of type bytea hold encrypted text, except id_hash. The key is not in the database.

-- The one GitHub App that this deployment uses.
create table github_app (
    only_one boolean primary key default true check (only_one),
    id bigint not null,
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
    person_id bigint not null,
    login text not null,
    avatar_url text not null,
    access_token bytea not null,
    -- Null when GitHub gave a token that does not expire.
    access_expires_at timestamptz,
    refresh_token bytea,
    created_at timestamptz not null default now(),
    expires_at timestamptz not null
);

create index sessions_expires_at on sessions (expires_at);
