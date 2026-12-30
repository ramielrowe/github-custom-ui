# Notes for agents

This file is for what agents need to know. The README is for people only. Keep it in plain English, with short and simple sentences and a neutral to
slightly warm tone, so that it reads well aloud. Put notes for agents here instead. `CLAUDE.md`
only points to this file.

## API

The API is defined once, in Rust, in `crates/backend/src/api`. `npm run generate` writes `openapi.json` and
`packages/sdk/src/api.generated.ts` from it. Don't edit those two by hand. The checks fail when they are out
of date.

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
