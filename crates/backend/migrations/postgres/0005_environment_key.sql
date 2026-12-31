-- The name of the environment in lower case, made by the backend. The database's own `lower` depends on
-- its settings, and GitHub ignores case here. For the rows that exist already, `lower` is close enough: it
-- can differ only for letters outside of ASCII, and what the check compares is the real name.
alter table approvals add column environment_key text;
update approvals set environment_key = lower(environment);
alter table approvals alter column environment_key set not null;

drop index approvals_waiting;
create unique index approvals_waiting on approvals (repo_id, environment_key, sha)
    where state = 'requested';
