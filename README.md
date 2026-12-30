# GitHub Custom UI

A self-hosted, customizable interface for GitHub Actions, deployments and environments. People sign in
with GitHub and act as themselves. Teams add their own React pages and components as a plugin.

**Status:** the foundation only. The backend answers "signed out" and "not implemented".

## Run it

You need Docker with Compose. In this folder, run:

```sh
docker compose up --watch
```

The first start compiles the backend, which takes a few minutes. Then open:

- <http://localhost:5173>: the frontend. It passes API requests on to the backend.
- <http://localhost:4010/oidc/.well-known/jwks>: a simulated GitHub, with an example organization called
  `acme`. The backend does not use it yet.

Changes to the frontend show at once. Changes to the Rust code restart its services.

## What is where

| Folder                    | Content                                                                           |
| ------------------------- | --------------------------------------------------------------------------------- |
| `crates/backend`          | The backend, in Rust. `src/api` defines the API.                                  |
| `crates/github-simulator` | A simulated GitHub for tests and local development                                |
| `openapi.json`            | The API description, generated from the backend                                   |
| `packages/sdk`            | What plugins and pages build on. Its API types are generated from `openapi.json`. |
| `packages/shell`          | The frontend, in React                                                            |

The API is defined once, in Rust. After changing it, run `npm run generate` and commit the result. The
checks fail if you forget.

## Check a change

You need the Rust version in `rust-toolchain.toml`, the Node.js version in `.node-version`, and the
database from the development stack:

```sh
npm ci
docker compose up --detach database
npm run check
```

To save Actions minutes, GitHub runs these checks by itself only on `main`. To run them for a pull
request, add the label `run-ci`. New commits are not checked until you remove the label and add it again.
GitHub shows the check as passed, though it was skipped, when a pull request gets another label later.

## Write a backend test against GitHub

Start a simulator, set it up, and point the code under test at `github.urls()`:

```rust
let github = Simulator::start("acme").await;
github.add_user("alice");
github.add_repo("web", RepoInput { private: true, access: &[("alice", Role::Write)], files: &[] });
let app = github.add_app(AppInput::for_tests(callback_url, webhook_url));
github.install(app.id, "alice", None);
let tokens = github.sign_in(app.id, "alice");
```

Runs move only when the test calls `advance`, `finish` or `fail`. Requests that the simulator does not
support answer 501. It is a model of GitHub, so anything security depends on also has to be tried on
the real one.
