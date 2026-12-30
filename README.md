# GitHub Custom UI

A self-hosted, customizable interface for GitHub Actions, deployments and environments. People sign in
with GitHub and act as themselves. Teams add their own React pages and components as a plugin.

**Status:** people can register the GitHub App and sign in. Everything else answers "not implemented".

## Run it

You need Docker with Compose. In this folder, run:

```sh
docker compose up --watch
```

The first start compiles the backend, which takes a few minutes. Then open:

- <http://localhost:5173>: the frontend. It passes API requests on to the backend.
- <http://localhost:5173/auth/setup>: the setup, which comes first. It registers and installs the GitHub App,
  then lets you sign in.

The stack uses a simulated GitHub at <http://localhost:4010>, with an example organization called `acme`.
There you can sign in as `alice`, `bob` or `carol` without a password.

Changes to the frontend show at once. Changes to the Rust code restart its services.

### With the real GitHub

You need to be an owner of a GitHub organization. Put these in a file called `.env` in this folder, which
Git ignores:

```sh
GITHUB_ORG=your-organization
ENCRYPTION_KEY=the output of: openssl rand -base64 32
```

Then start the stack with both files, and open <http://localhost:5173/auth/setup>:

```sh
docker compose -f compose.yaml -f compose.github.yaml up --watch
```

This registers a private GitHub App in your organization. To remove everything again, delete the app on
GitHub and run the same command with `down --volumes` instead of `up --watch`.

## Settings of the backend

| Variable         | Meaning                                                                                                               |
| ---------------- | --------------------------------------------------------------------------------------------------------------------- |
| `PUBLIC_URL`     | Where browsers reach the app, such as `https://ci.example.com`. It needs https, except on localhost.                  |
| `GITHUB_ORG`     | The one GitHub organization that this deployment serves                                                               |
| `ENCRYPTION_KEY` | Protects the GitHub tokens and the app's private key in the database. Keep it away from the database and its backups. |
| `DATABASE_URL`   | A PostgreSQL address                                                                                                  |
| `WEBHOOK_URL`    | Where GitHub sends webhooks. Normally left out, which means `/webhooks/github` on `PUBLIC_URL`.                       |
| `PORT`           | 4000 if left out                                                                                                      |

Without the key, the saved app and sign-ins are lost. To start over, delete the app on GitHub, run
`backend forget-app`, and open `/auth/setup` again. If `PUBLIC_URL` changes, change the callback URL and
the setup URL in the app's settings on GitHub too.

## How signing in works

- `/auth/sign-in?returnTo=/some/page` sends the browser to GitHub, and back to that page. GitHub lets only
  members of the organization authorize the app. They also need access to a repo that it is installed on.
- The browser gets a random cookie that lasts 30 days. The GitHub tokens stay in the backend, encrypted.
- A backend handler takes a `SignedIn` argument and calls GitHub as that person with `get` or `send`.
  Those refresh the token when needed, once, even with several copies of the backend.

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
