# Notes for agents

This file is for what agents need to know. `CLAUDE.md` only points to it.

The README is for people only. Assume that readers already understand GitHub, CI/CD, and application and
infrastructure technologies. Don't explain those basics or oversimplify the prose. Avoid complex grammatical
structures, and no em-dashes. Write it in a neutral to slightly warm tone. Ensure that it would read well for
someone who sub-vocalizes as they read.

## Screenshots

- The screenshots of the README and the guides are in `docs/images`. After a visible change to a page, retake those that show it.
- Take them at a width of 1280 with a scale of 2. Reduce them to 256 colors, and add a border of 2 pixels, because
  a white page has no edge on GitHub.
- `shop-*` show the plugin of `ramielrowe-test-org/custom-ui-test`, with the data of its real runs. Where artifacts cannot be
  downloaded, rebuild the test reports from its `shared/catalog.json`, with the results of those runs. `own-look` shows the sample
  of that name, `release-board` and `live-data` show the sample `release-board`, and the others show the default config.
- The README has only light screenshots.
- Wait until everything on the page has loaded, such as the test counts in `shop-*`.
- This repo is public. Show only data from the simulator or from public repos, and no photos of people. The avatars in `shop-*` are
  replaced with a letter for that.

## Guides

To write a plugin, start with [`PLUGINS.md`](PLUGINS.md). It is mainly for agents, who often read it from another repo. So its links are
complete addresses, and it points to the guides rather than repeating them. After you move a file or rename a heading that it links to, or change
what the SDK exports or how plugins are built, check it too.

`docs/evolving-plugins.md` links to files of `ramielrowe-test-org/custom-ui-test` and says how that repo does things. After a change to its
formats or to `shared`, check the guide too. Its numbers about time and limits come from GitHub's pages, so check them there.

## API

The API is defined once, in Rust, in `crates/backend/src/api`. `npm run generate` writes `openapi.json` and
`packages/sdk/src/api.generated.ts` from it. Don't edit those two by hand. The checks fail when they are out
of date.

## Frontend

- Standard pages use only what `@github-custom-ui/sdk` exports, like any plugin. If a page needs more, add it
  to the SDK. New slots and replaceable parts go in `packages/sdk/src/plugin.ts`.
- Standard pages load data only through the SDK's hooks and do not poll, because change signals refresh those.
  The exceptions are what GitHub does not report: the steps of a running job, and a new attempt or a log that
  GitHub shows a moment later.
- A change that stops, repeats or switches off something asks first, with `Confirm`. Its button is there only when the person has
  write access and the operator has not switched the action off.
- Pages are made of the shared components in `packages/sdk/src/ui`, and of Tailwind classes for layout. No CSS
  files. A plugin can replace each shared component under its `ui.` name, and then has to change it everywhere. So
  never write a plain `<button>`, field or table that looks like the shared one. A part that can contain others of
  its kind needs `nests`.
- Take colors, fonts and corners only from the names in `packages/sdk/theme.css`, never from Tailwind's palette, or
  a plugin's theme does not reach them.
- `customUi` in `packages/shell/custom-ui.ts` adds each plugin's folder and its `theme.css` to `shell.css`. Tailwind
  looks for class names nowhere else. It keeps what it started with, so the development server restarts when the
  config changes or a plugin gets a `theme.css`.
- `main.tsx` imports `shell.css` before the plugins, because the first file sets the order of the CSS layers.
- `Alert` and `Loading` also show before anyone is signed in.
- Base UI does the behavior of `Dialog` and `Menu`. Keep its types out of the SDK. Mark components that use it as
  `/* @__PURE__ */`, so that apps without them don't load it. Some of its other parts add `<style>` elements,
  which the content security policy blocks.
- The tests in `packages/shell/test` use `open` from `open.tsx`, which shows the app with a pretend backend.
- Keep types of TanStack Query and Router out of what the SDK exports. Its version 1 will be frozen, and
  their next major version must not break plugins. Approvals go in `src/preview.ts`, which can still change.
- When a plugin needs something from those libraries, add a small hook or option of our own to the SDK, like
  `useLoad` and `useFilters`. Shared libraries are listed under `dedupe` in `packages/shell/custom-ui.ts`, so
  that the page has one copy of each.
- `refresh` in `packages/sdk/src/keys.ts` turns `ChangeSignal`s into the queries to load again, for actions
  and for live updates. Data that plugins load themselves is not part of that.
- The content security policy is in `packages/shell/custom-ui.ts` and also holds in development. The part
  that only works as a header is in `crates/backend/src/frontend.rs`.
- Nobody may get any part of the built frontend without a session, or learn what is in it. `frontend.rs`
  sees to that. So the sign-in page is plain HTML from the backend, and plugins cannot change it. Never put
  the names of plugins or pages in anything that is public, such as `/health` or an error.
- Data of one person must not outlive them: keep it in the client from `DataContext`.

## Checks

`npm run check` needs PostgreSQL and Redis, from the services `test-database` and `test-redis` in `compose.yaml`. Actions minutes are limited, so run the checks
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
It keeps apps and sign-ins in `STATE_FILE`, because the backend's database remembers them too.
Both are on the volume `data`, so that they are deleted together. The stack itself uses SQLite.

## Signing in

- To act as the signed-in person, take a `SignedIn` argument in the handler and call GitHub with its `get`
  or `send`. They refresh the token when needed. Never read tokens from the database yourself.
- Only active members of the organization get in, or of the team in `GITHUB_TEAM`. `access.rs` checks that before
  anything about a person is saved. `SignedIn` checks again every ten minutes, and gives up an hour after the
  last good check if GitHub does not answer. The team is known only by its slug.
- All windows of a browser share one session. So the SDK sends the ID of the person that it shows, and
  `SignedIn` refuses the request if someone else is signed in. Every handler that changes something has to
  take `SignedIn`.
- GitHub accepts a refresh token once. `sessions.rs` locks for that, within one copy of the backend and between
  several. Don't hold a database connection during other calls to GitHub.
- `get` follows redirects within the API. `send` gives them back, for example for log downloads.
- No token, code or key goes to the browser, the log or an error message. Types that hold one have no `Debug`.
- The backend serves the pages under `/auth` itself. `/auth/sign-in?returnTo=/path` starts a sign-in.
- Without a registered app, the backend logs the setup link when it starts. The code in it comes from
  `ENCRYPTION_KEY`.

## Live updates

- A webhook becomes a `Change` in `webhooks/mod.rs`. `live::publish` sends it through the database to every copy
  of the backend, and `live.rs` passes it to the open pages. `packages/sdk/src/live.ts` receives it there.
- A `Change` about a repo needs the repo's ID, because only people who can see that repo may hear of it.
- Signals are hints. They never carry data, some get lost, and some come twice. A page that connects again loads
  everything again. So never rely on a webhook for anything that has to happen.
- GitHub sends nothing when a step of a job starts or ends. A page that shows steps has to ask regularly.
- A new kind of event also goes into `EVENTS` in `auth/setup.rs`. Apps that exist already don't get it until an
  owner adds it in the app's settings on GitHub.
- Not tried on the real GitHub yet: that `status=failure` in `webhooks/replay.rs` also finds webhooks that got no
  answer at all, that `/user/installations/{id}/repositories` leaves out what a person can't see, and that
  a replayed webhook has a good signature.
- `GET /signals` never ends by itself, so in tests don't wait for its whole body. `Live::stop` ends all streams.

## Live data

`docs/live-data.md` is the guide for teams. The code is in `src/live_data`, `api/live_data.rs` and `actions/live-data`.

- A job sends GitHub's token to `POST /live-data/pass`, and gets a pass that it sends with each `POST /live-data`. The
  pass is sealed with the `Vault`, so every copy of the backend can read it, and none has to remember it.
- Tokens for this have another audience than those for `/deploy-check`. Keep them apart: `Purpose` in `oidc.rs`.
- Where a value goes comes only from the pass, never from the request. The key has the ID of the repo that GitHub
  gave, and a reader's repo ID comes from a check of their access. So nobody reads a run through another repo.
- Any script in a job can publish anything. Never let it decide about access or approvals.
- With SQLite the values are in memory, and with `REDIS_URL` in Redis. PostgreSQL without Redis has none, because several
  copies could run. `in_both!` in `tests/live_data.rs` tests both kinds.
- The signal `live_data` has no values either. The backend sends at most one for a run each half second, because a
  matrix would otherwise fill the queue of `live.rs`, and then every page loads everything again.
- The command `live-data` must never fail or slow down a job because of the server. It only fails for wrong use. It must
  not print a pass or a token, because scripts write its output to files.
- Tried on the real GitHub: `check_run_id` in the token is the ID of the job in the API. Not tried yet: how long a long job
  can get new tokens.

## Data and actions

- Handlers about a repo go through `RepoApi`, which refuses repos outside the organization.
- Every change goes through `audit::change`. It checks `DISABLED_ACTIONS` and writes to `audit_log`, also when
  GitHub refuses. Its details must not hold the values of inputs, because someone could type a secret there.
- `SignedIn::get` always asks GitHub, with an ETag. An answer that did not change is free of the person's rate
  limit. The copies in `answers.rs` belong to one session. `limits.rs` says how much one person can ask for at
  the same time.
- A deployment's `payload` comes from whoever can write deployments, in any form. Pass it on, and never decide by it.
- `/github` reads only the paths in `ALLOWED` in `api/github.rs`. Add none that answer with a file, a redirect
  or a token.
- Cursors are GitHub's page numbers, except for approvals, where they are the ID of the last one.
- `api/artifacts.rs` reads one file from an artifact, and `remote_file.rs` fetches only the parts that this
  needs. GitHub's storage sends the whole file for a range that counts from the end, so always name the start.
- An artifact's content is written by whatever ran in the workflow, on a public repo also by strangers. Send it
  as plain text only, and never base a decision about access or approvals on it.
- When a whole run starts again, GitHub deletes its earlier artifacts. When only the failed jobs run again, it keeps
  those of the jobs that passed (tried once). Not tried yet: reading artifacts with a person's token.

## Approvals

`docs/approvals.md` is the guide for teams. The code is in `src/approvals` and `api/approvals.rs`.

- What makes an approval count is `check.rs`, and not the page. A deploy job sends GitHub's token for the job
  to `POST /deploy-check`. Each approval belongs to one run, and works once, in its first attempt. Anything
  unexpected has to be a no.
- The check has to be a step of the deploy job. In another job, a re-run of only the deploy job skips it.
- Read files, and compare commits, at the SHA from `read_head`, and never by the name of a branch. A tag can have
  the same name.
- The token's `sub` is not checked on purpose. Repos can choose its form, and other claims say the same.
- The rules in `.github/approvals.yml` count only on the default branch, and are read again for each approval.
  A file with a mistake must stop everything, and never look like there were no rules.
- Every step between two states is one SQL statement in `database/approvals.rs` that names the state before.
  The approval is taken before GitHub starts the run. If GitHub did not say whether it started, the approval
  is over.
- The end of a run is read from GitHub when someone looks at the approval, because webhooks get lost.
- Trouble while gathering warnings becomes a warning. It must not break the page.
- Someone who cannot see a repo gets the same answer for its approvals as for ones that don't exist.
- The step in `actions/check-approval` runs in `tests/approvals.rs`. It tries again for 409, 5xx and no answer.
- Lists read single repos by ID while up to ten have approvals, and all of a person's repos after that. The second
  is slow with thousands of repos.
- Not tried on the real GitHub yet: `/repositories/{id}`, which GitHub does not document. Approvals look missing if it
  does not work.
- `policy.rs` finds the step by the folder name `check-approval`. Its warnings are help, and protect nothing.
- Pull request approvals, the second style, are not built yet.

## Database

All SQL is in `crates/backend/src/database`. Other modules call its functions and don't use `sqlx`.

- `Database` is PostgreSQL or SQLite. Write a query once for both, with `execute!` or `on!`. Pass times in
  from the backend, and don't use `now()`. A query with `returning` uses `fetch_all`, because `fetch_one` hides
  a failed commit on SQLite.
- With SQLite, one copy of the backend runs, and a file lock sees to that. What copies tell each other through
  PostgreSQL, such as live updates and locks on sessions, stays in memory then.
- SQLite has one writer at a time. Don't call GitHub with a transaction open. The one exception is
  `sessions::lock` with PostgreSQL.
- Compare names of environments by `environment_key`, and never with the database's `lower`.
- Migrations are in `crates/backend/migrations`, and run when the backend starts. A change needs one in each
  folder, with the same number. A test compares columns and names of indexes, but not checks or conditions.
  Never change one that is on `main`.
- Tests that need a database are functions that take a `Database` and are listed in `on_both!`. That makes a
  test with each kind. For PostgreSQL only, use `#[sqlx::test(migrator = "backend::database::POSTGRES_MIGRATIONS")]`.

## Production image

- `Dockerfile` makes it, and `deploy/compose.yaml` is the example with one container and SQLite. The other
  files in `deploy` are overrides, for PostgreSQL and for building the image instead of downloading it.
- CI publishes two images to `ghcr.io` after the checks pass on `main`, each as `main` and `sha-<commit>`. A
  commit gets none if newer ones arrive while it waits. Don't run an old workflow run again, because that would
  move `main` back. Pull requests build no images. So build both in the
  session after a change to them, the second with `--target builder`.
- The second is the stage `builder`. Teams build the frontend of their own repo in it, with `build-ui`, which is
  `packages/shell/build-ui.ts`. They put the result on top of the production image of the same tag. So the paths
  `/ui` and `/srv/frontend` and the name `build-ui` are a promise to them.
- Both hold the licenses of what is in them. `crates/notices.sh` collects those of the crates, and stops the build
  if one is missing. Vite writes `licenses.md` beside the frontend, which the backend does not serve.
- The final image has no shell and no other tools. What an operator needs inside becomes a command of the backend,
  like `backup`. The builder of the backend has to use the same Debian release, because of glibc.
- A command that opens the database takes the lock on the SQLite file, so it only runs while the app is stopped.
  `backup` is the exception.
- The frontend is built only from the folders and files that the stage `builder` copies.
