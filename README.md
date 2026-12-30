# GitHub Custom UI

A self-hosted, customizable interface for GitHub Actions, deployments and environments. People sign in
with GitHub and act as themselves. Teams add their own React pages and components as a plugin.

**Status:** the foundation, and the frontend with its plugin system. The backend answers "signed out" and
"not implemented".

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
| `packages/standard-pages` | The standard pages, which are a plugin too                                        |
| `packages/shell`          | The frontend that runs the plugins, in React                                      |
| `examples/release-board`  | A sample plugin                                                                   |
| `custom-ui.json`          | Which plugins are built into the frontend                                         |

The API is defined once, in Rust. After changing it, run `npm run generate` and commit the result. The
checks fail if you forget.

## Customize it

Teams write plugins that add pages, add to the standard pages, or replace parts of them. See
[Write a plugin](docs/plugins.md).

## Check a change

You need the Rust version in `rust-toolchain.toml`, the Node.js version in `.node-version`, and the
database from the development stack:

```sh
npm ci
docker compose up --detach database
npm run check
```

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
