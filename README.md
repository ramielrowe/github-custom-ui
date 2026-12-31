# GitHub Custom UI

GitHub Custom UI is a self-hosted, customizable frontend for GitHub Actions, deployments and environments.
It runs as your own GitHub App and serves one organization. People sign in with GitHub and act as themselves,
so their existing repo permissions apply. With React plugins, teams can add their own pages, and extend or
replace the built-in ones.

![Overview page of a team's own plugin. It shows the versions in staging and production, the latest deployments and the latest test runs.](docs/images/shop-overview.png)

This overview page is a plugin. It comes from our [example shop](https://github.com/ramielrowe-test-org/custom-ui-test), and [Plugins](#plugins)
shows more of it.

The project is still young. Today it can:

- list workflow runs, with their jobs, steps and logs
- dispatch, re-run and cancel workflow runs, and enable or disable workflows
- show the latest deployment of each environment, and the deployment history
- require an approval from a team before a deployment, without GitHub's required reviewers
- load plugins with your own pages and components

Logs are available once a job has finished. Until then, the page links to the live log on GitHub.

This is a failed run on the standard pages:

![The page of a failed run, with its jobs, the steps of the selected job, and the log opened at the step that failed](docs/images/run.png)

## Quick start

The development stack needs only Docker Compose. It includes a GitHub simulator, so you can try everything
without a GitHub account.

```sh
docker compose up --watch
```

The first start takes a few minutes, because it compiles the backend. When it is ready, the backend logs a
setup link. Open it to register and install the app, then sign in as Alice, Bob or Carol. The simulator asks
for no password.

To try approvals, request a deployment to production as Alice, on the Environments page of a repo. Then sign in
as Bob and approve it.

Frontend changes reload in the browser. Changes to the Rust code restart the backend and the simulator.

## Run it against GitHub

You need to be an owner of a GitHub organization. Generate an encryption key:

```sh
openssl rand -base64 32
```

Put it in `.env`, together with the name of the organization:

```sh
GITHUB_ORG=your-organization
ENCRYPTION_KEY=your-key
```

Then start the stack with the GitHub override:

```sh
docker compose -f compose.yaml -f compose.github.yaml up --watch
```

Open the setup link from the backend log. The setup registers a GitHub App that your organization owns, and
you choose which repos it is installed on.

To stop and delete everything, delete the app on GitHub and run:

```sh
docker compose -f compose.yaml -f compose.github.yaml down --volumes
```

### Webhook tunnel

The override also starts a Cloudflare quick tunnel, so that GitHub can deliver webhooks to your machine. It
needs no Cloudflare account. It exposes only the endpoints for webhooks, for the [approval](#deployment-approvals)
of deploy jobs, and for [live data](#live-data) from jobs. The backend verifies the signature of every webhook and every job
token. The hostname changes on each start, and the backend updates the app's webhook URL to match.

If the tunnel is not up within a minute, the backend logs a warning and starts without it. What to do next
depends on the setup:

- **Before the setup:** restart the stack and wait for the tunnel. An app that is registered without a webhook
  URL never receives webhooks. If your network blocks the tunnel, you can still do the setup and work without
  live updates.
- **After the setup:** everything still works, but open pages no longer update live. Reload them to see
  changes, or restart the stack to try the tunnel again.

A tunnel can also drop later. If open pages stop updating, restart the stack.

If your app was registered before this project had the tunnel, [register it again](#register-the-app-again).

## Deploy

Each change on `main` is published as an image, `ghcr.io/ramielrowe/github-custom-ui`. It contains the backend and
the frontend with the standard pages. To include plugins, [add them](#add-your-plugins) in an image of your own.

[`deploy/compose.yaml`](deploy/compose.yaml) runs the app as a single container. It keeps its data in a SQLite
file on a volume, so it needs no database server. Clone this repo, and put these settings in `deploy/.env`:

```sh
PUBLIC_URL=https://ci.example.com
GITHUB_ORG=your-organization
ENCRYPTION_KEY=your-key
```

Generate the key with `openssl rand -base64 32`, and keep a copy in a safe place. Then start the container:

```sh
cd deploy
docker compose up --detach
docker compose logs app
```

The log contains the setup link, which registers the GitHub App. Before you open the link, set up HTTPS and make
sure that GitHub can reach the webhook URL.

To update, make a [backup](#database) first, because an older version cannot open an updated database. Then run
`git pull` for changes in `deploy`, and get the new image:

```sh
docker compose pull
docker compose up --detach
```

The tag `main` always follows the newest version. For a fixed one, set `IMAGE` in `deploy/.env` to
`ghcr.io/ramielrowe/github-custom-ui:` and one of the `sha-` tags from the
[list of images](https://github.com/ramielrowe/github-custom-ui/pkgs/container/github-custom-ui).
The images are for `linux/amd64`. On other platforms, [build the image yourself](#build-from-a-fork).

### Use PostgreSQL

SQLite suits most installations. Use PostgreSQL if you want to run several copies of the backend, or if you already
have a server. [Database](#database) compares the two. Choose before you register the app, because you cannot move
an installation later.

Two more files in `deploy` change the setup from SQLite to PostgreSQL:

- **[`compose.postgres.yaml`](deploy/compose.postgres.yaml)** adds a PostgreSQL container with its own volume. Add
  these lines to `deploy/.env`, and generate the password with `openssl rand -hex 32`:

  ```sh
  COMPOSE_FILE=compose.yaml:compose.postgres.yaml
  POSTGRES_PASSWORD=your-password
  ```

- **[`compose.external-postgres.yaml`](deploy/compose.external-postgres.yaml)** uses a server that you already have.
  Add these lines instead:

  ```sh
  COMPOSE_FILE=compose.yaml:compose.external-postgres.yaml
  DATABASE_URL=postgres://user:password@db.example.com/custom_ui
  ```

Compose reads `COMPOSE_FILE` by itself, so the commands to start and update the app stay the same.
[Backups](#database) work differently.

### Reverse proxy

The container listens for plain HTTP on `127.0.0.1:4000`. Put a reverse proxy in front of it that terminates TLS
for `PUBLIC_URL`. Use HTTP/2, because every visible tab keeps one connection open for live updates. The proxy
should not buffer or time out these responses. They carry a keep-alive every 15 seconds.

GitHub needs `/webhooks/github`. Your runners need `/deploy-check` for approvals, and `/live-data` and
`/live-data/pass` for live data. If the app is on a private network, expose these paths on another hostname. Then set `WEBHOOK_URL` to the full URL, such as
`https://hooks.example.com/webhooks/github`. Jobs use `https://hooks.example.com` for the approval step and for live data.

To try the image on your own machine without a proxy, set `PUBLIC_URL=http://localhost:4000`. GitHub cannot reach
it then, so there are no live updates, and approvals do not work. Before you move to a public address,
[register the app again](#register-the-app-again).

### Add your plugins

[Write a plugin](docs/plugins.md) explains how to build one. You can keep your plugins in a repo of your own, and
[build an image](docs/plugins.md#build-an-image-from-your-own-repo) on top of ours. That needs no fork.
Set `IMAGE` in `deploy/.env` to the name of your image.

### Build from a fork

If you prefer a fork, put your plugins in `packages`, for example in `packages/acme-releases`. Run
`npm install` once to add the new package to `package-lock.json`, and list it in `custom-ui.json`. If a plugin calls
another service, add the address to `connect` in the same file.

Then let Compose build the image from your files. Add this line to `deploy/.env`:

```sh
COMPOSE_FILE=compose.yaml:compose.build.yaml
```

With PostgreSQL, add its file at the end of the same line.

Build and start the image after each change, also when you merge a new version from this repo:

```sh
docker compose build --pull
docker compose up --detach
```

To leave `custom-ui.json` as it is, use a file of your own. Set `CUSTOM_UI_CONFIG` in `deploy/.env` to its path,
relative to the root of the repo. The file has to be in `packages` or `examples`.

### Other platforms

The image also runs on Kubernetes and other container platforms, with the settings from
[Configuration](#configuration). Keep these points in mind:

- It listens on port 4000, and `/health` is the health check.
- It runs as user and group 65532. With SQLite, this user needs write access to the folder of the database. For a
  bind mount, change the owner of the folder on the host. On Kubernetes, set `fsGroup`.
- The root filesystem can be read-only.
- Allow 30 seconds for a graceful stop.
- With PostgreSQL, set `DATABASE_URL` and leave out the volume.

`deploy/compose.yaml` passes on only the variables that it lists. To change others, edit the file.

## Configuration

The backend is configured through environment variables. The Compose files set the required ones for
development.

| Variable           | Required | Description                                                                                                                                                                                                                         |
| ------------------ | -------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `PUBLIC_URL`       | yes      | The origin that browsers use, such as `https://ci.example.com`. It must use HTTPS, except on localhost.                                                                                                                             |
| `GITHUB_ORG`       | yes      | The GitHub organization to serve.                                                                                                                                                                                                   |
| `ENCRYPTION_KEY`   | yes      | 32 random bytes in base64. It encrypts the stored credentials, so keep it apart from the database.                                                                                                                                  |
| `DATABASE_URL`     | yes      | The database: a PostgreSQL URL, or a file such as `sqlite:///data/custom-ui.db`. See [Database](#database).                                                                                                                         |
| `GITHUB_TEAM`      | no       | The slug of a team. Only its members can sign in, including members of its child teams.                                                                                                                                             |
| `WEBHOOK_URL`      | no       | The full URL where GitHub delivers webhooks. With an HTTPS `PUBLIC_URL`, it defaults to `/webhooks/github` on that origin.                                                                                                          |
| `FRONTEND_DIR`     | no       | The built frontend, which `npm run build` writes to `packages/shell/dist`. The image sets it. Without it, the backend serves no frontend. The Compose stack leaves it out, because Vite serves the frontend there.                  |
| `DISABLED_ACTIONS` | no       | A comma-separated list of actions to turn off for everyone: `run.cancel`, `run.rerun`, `workflow.dispatch`, `workflow.enable`, `workflow.disable`, `approval.request`, `approval.approve`, `approval.reject` and `approval.cancel`. |
| `REDIS_URL`        | no       | A Redis server for [live data](#live-data) from jobs, such as `redis://cache:6379`. You need it for live data with PostgreSQL.                                                                                                      |
| `PORT`             | no       | The port to listen on. The default is 4000.                                                                                                                                                                                         |

If you change `PUBLIC_URL` after the setup, also update the homepage, callback and setup URLs in the GitHub
App's settings. The backend updates a changed `WEBHOOK_URL` on GitHub by itself. If there was no webhook URL
during the setup, you have to [register the app again](#register-the-app-again).

## Operations

### Access

Only members of the organization can sign in, or only members of `GITHUB_TEAM` if you set it. Membership is
checked again every ten minutes. If GitHub is unreachable, a session stays valid for up to an hour after the
last successful check. If you rename the team on GitHub, update `GITHUB_TEAM`.

The frontend bundle contains your plugins, so the backend serves it only to people who are signed in.

### Database

The backend supports PostgreSQL and SQLite. It creates the tables and updates them when it starts.

SQLite is the simpler choice, because it needs no database server. It has a few limits:

- Only one copy of the backend can run. A second one waits up to 30 seconds for the first to stop, and then
  exits. On your host, choose a deployment strategy that stops the old copy first. Each update has a short
  downtime.
- The file has to be in a folder that exists, on a local disk or a block volume that survives restarts. Mount the
  whole folder, because SQLite keeps more files beside the database. Network filesystems such as NFS do not
  work.
- Do not write to the database with other tools while the backend runs.
- In a SQLite URL, the path needs three slashes to be absolute, and options are not supported.

The `backup` command copies a SQLite database to a new file while the backend runs. A plain copy of the file can
miss recent changes. With the setup in `deploy`, run:

```sh
docker compose exec app backend backup /data/backup.db &&
  docker compose cp app:/data/backup.db . &&
  docker run --rm --volume custom-ui_data:/data debian:trixie-slim rm /data/backup.db
```

The last command deletes the copy on the volume. The image has no shell, so it takes another container. Store the
backup away from the repo and from the encryption key.

To restore a backup, stop the backend, delete `custom-ui.db-wal` and `custom-ui.db-shm`, and replace
`custom-ui.db` with the backup. The file has to belong to the user that runs the backend. With the setup
in `deploy`, run the commands below. On a new host, start the app once before that, so that the volume exists.

```sh
docker compose stop
docker run --rm --volume custom-ui_data:/data --volume "$PWD:/backup:ro" debian:trixie-slim sh -c \
  'cd /data && install -o 65532 -g 65532 -m 600 /backup/backup.db new.db &&
   rm -f custom-ui.db-wal custom-ui.db-shm && mv new.db custom-ui.db'
docker compose start
```

With `compose.postgres.yaml`, use the tools of PostgreSQL for a backup:

```sh
docker compose exec -T database pg_dump --username custom_ui --format custom > backup.dump
```

To restore it, start the app once on a new host, and then run the commands below. They replace the whole database.

```sh
docker compose stop app
docker compose exec -T database pg_restore --username custom_ui --dbname postgres --clean --if-exists --create < backup.dump
docker compose start app
```

With PostgreSQL, you can run several copies and update them without downtime.

You cannot move an installation from one database to the other. If you switch, you have to
[register the app again](#register-the-app-again), and the audit log and approvals stay in the old database.

### Live updates

Open pages update through webhooks, so GitHub has to be able to reach `WEBHOOK_URL`. Without webhooks,
everything else still works, and a reload shows the current state.

### Deployment approvals

With approvals, one person requests a deployment and a member of an approver team approves it. The backend then
dispatches the deploy workflow as the approver, and a step in the deploy job verifies the approval. This works on
private repos with the GitHub Team plan.

Runners have to be able to reach `/deploy-check` on the origin of `PUBLIC_URL` or `WEBHOOK_URL`. While the backend
is down, protected deployments stop. [Approve deployments](docs/approvals.md) covers the setup of a repo, the
GitHub settings that approvals rely on, and the emergency procedure.

### Live data

Workflow jobs can publish small JSON values while they run, such as test counts, and plugins show them.
[Show live data from jobs](docs/live-data.md) explains how.

Each job identifies itself with a token from GitHub, so there is no secret to set up. Only repos of your
organization can publish, and only people who can see the repo can read. The values are kept for 24 hours after the
last update:

- **With SQLite**, they are in memory. A restart clears them.
- **With `REDIS_URL`**, they are in Redis, unencrypted. Use a `rediss://` URL if the connection leaves your network. The
  backend also starts and works while Redis is down, only without live data.
- **With PostgreSQL and no `REDIS_URL`**, live data is off. Several copies of the backend can run there, and they need a
  shared place for it.

To add Redis to the setup in `deploy`, add [`compose.redis.yaml`](deploy/compose.redis.yaml) to `COMPOSE_FILE` in
`deploy/.env`. For PostgreSQL in a container, that is:

```sh
COMPOSE_FILE=compose.yaml:compose.postgres.yaml:compose.redis.yaml
```

For a Redis server that you already have, set only `REDIS_URL`. Give it a memory limit and the eviction policy
`volatile-lru`, which removes only keys that expire. If other applications keep such keys there, use a separate server.

### Audit log

Every change that someone makes through the app is recorded in the `audit_log` table, with the person, the
repo, the action, the time and the outcome. For workflow dispatches, it records the names of the inputs but
not their values, because those could contain secrets. Comments on approvals are only in the `approvals` table.

### Register the app again

You need this if you lose the encryption key, or if the app was registered without a webhook URL.

1. Delete the app on GitHub.
2. If you lost the key, set a new `ENCRYPTION_KEY`. If the webhook URL was missing, set `WEBHOOK_URL`. In the
   Compose stack, the tunnel sets it for you.
3. Run the backend once with the `forget-app` command. This also signs everyone out. With SQLite, stop the backend
   first. With the Compose stack, the commands are:

   ```sh
   docker compose -f compose.yaml -f compose.github.yaml stop backend
   docker compose -f compose.yaml -f compose.github.yaml run --rm backend cargo run -p backend forget-app
   ```

   With the setup in `deploy`, use:

   ```sh
   docker compose stop app
   docker compose run --rm app forget-app
   ```

4. Start the backend, or restart it if it is still running. With the setup in `deploy`, use
   `docker compose up --detach`, because `start` and `restart` ignore changes in `.env`. In the Compose stack,
   check the log for a tunnel warning first. Then open the new setup link.

In the Compose stack, the last command in step 3 also starts the tunnel and its proxy. If you don't want to start the
stack again, stop them with:

```sh
docker compose -f compose.yaml -f compose.github.yaml down
```

## Plugins

A plugin is a package of React components that is built into the frontend. It can add pages, fill slots in the
standard pages, or replace parts of the UI. `custom-ui.json` lists the plugins to include, and its optional `title`
sets the name of the app.

The SDK includes the components of the standard pages, so a plugin matches the rest of the app by default. For
everything else, plugins can use Tailwind CSS. One plugin can also give the whole app its own look, from the
colors to the layout.

Plugins can turn a workflow into a form that fits your team. In the example shop, this form deploys a pull request to
staging. Before anything starts, it shows what will change:

![A form that deploys to staging, with a choice of pull requests and services, and a list of the versions that will change](docs/images/shop-deploy.png)

Plugins can also show what a workflow produced. This report lists the shop's tests, and a failed test opens to show its
details:

![A test report with 20 passed and 2 failed tests. One failed test is open, and shows the expected value, the actual value and the requests](docs/images/shop-test-results.png)

[`PLUGINS.md`](PLUGINS.md) is the entry point for plugin authors, and a good first page to give to a coding agent.
[Write a plugin](docs/plugins.md) covers the SDK. [Let a plugin evolve](docs/evolving-plugins.md) is about the design: where to
keep data, and how to change workflows and plugins without breaking each other. There are two working samples:
[`examples/release-board`](examples/release-board) adds pages, and [`examples/own-look`](examples/own-look) changes
the look of everything. The guide has [a screenshot of that look](docs/plugins.md#give-the-whole-app-your-own-look).
The [example shop](https://github.com/ramielrowe-test-org/custom-ui-test) is a complete plugin in a repo of its own,
with the workflows behind it.

## Repository layout

The frontend is TypeScript and React. The backend is Rust.

- `deploy`: the Compose files for a deployment, with SQLite or PostgreSQL
- `packages/shell`: the frontend application that loads the plugins
- `packages/standard-pages`: the built-in pages, which are a plugin too
- `packages/sdk`: the plugin SDK, with the shared components and the theme
- `actions/check-approval`: the step that verifies an approval in a deploy job
- `actions/live-data`: the step that lets a job publish live data
- `examples`: the sample plugins
- `crates/backend`: the API, sign-in, approvals and webhook handling
- `crates/github-simulator`: the GitHub simulator for development and tests

## Development

Install the Node.js and Rust versions from `.node-version` and `rust-toolchain.toml`. Then install the
packages, start PostgreSQL and Redis for the tests and run all checks:

```sh
npm ci
docker compose up --detach test-database test-redis
npm run check
```

After an API change, run `npm run generate` and commit the updated OpenAPI document and TypeScript types.

CI runs on every push to `main`. To save Actions minutes, it runs on a pull request only when you add the
`run-ci` label. After pushing more commits, remove the label and add it again.

## License

GitHub Custom UI is available under the [Apache License 2.0](LICENSE).
