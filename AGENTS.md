# Notes for agents

This file is for what agents need to know. `CLAUDE.md` only points to it.

The README is for people only. Keep it in plain English, with short and simple sentences and a neutral to
slightly warm tone, so that it reads well aloud.

## API

The API is defined once, in Rust, in `crates/backend/src/api`. `npm run generate` writes `openapi.json` and
`packages/sdk/src/api.generated.ts` from it. Don't edit those two by hand. The checks fail when they are out
of date.

## Frontend

- Standard pages use only what `@github-custom-ui/sdk` exports, like any plugin. If a page needs more, add it
  to the SDK. New slots and replaceable parts go in `packages/sdk/src/plugin.ts`.
- Keep types of TanStack Query and Router out of what the SDK exports. Its version 1 will be frozen, and
  their next major version must not break plugins. Approvals go in `src/preview.ts`, which can still change.
- `refresh` in `packages/sdk/src/keys.ts` turns a `ChangeSignal` into the queries to load again. Most actions
  use it now, and live updates should too.
- The content security policy is in `packages/shell/custom-ui.ts` and also holds in development. The server
  that will serve the built page has to add the header in `docs/plugins.md`.
- Data of one person must not outlive them: keep it in the client from `DataContext`.

## Checks

`npm run check` needs the database from the development stack. Actions minutes are limited, so run the checks
locally, and add the label `run-ci` to a pull request only when someone asks for it. Two traps:

- Another label added after `run-ci` makes the check look passed, though it was skipped.
- Nothing runs while the pull request has a merge conflict. Resolve it, then remove the label and add it again.

## Tests against GitHub

Start a simulator, set it up, and point the code under test at `github.urls()`:

```rust
let github = Simulator::start("acme").await;
github.add_user("alice");
github.add_repo("web", RepoInput { private: true, access: &[("alice", Role::Write)], files: &[] });
let app = github.add_app(AppInput::for_tests(callback_url, webhook_url));
github.install(app.id, "alice", None);
let tokens = github.sign_in(app.id, "alice");
```

Runs move only when the test calls `advance`, `finish` or `fail`. The simulator answers 501 or panics on
anything it does not support, so extend it rather than work around it. It is a model of GitHub, so anything
security depends on also has to be tried on the real one.

In the development stack it listens on <http://localhost:4010>, with an example organization called `acme`.
The backend does not use it yet.
