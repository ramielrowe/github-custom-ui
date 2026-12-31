-- Webhooks that failed before this time were already sent again, or are too old to matter.
alter table github_app add column webhooks_checked_at timestamptz not null default now();
