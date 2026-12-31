# GitHub Custom UI

GitHub Custom UI is a web page for your GitHub Actions, deployments and environments. You host it yourself,
and shape it to fit your team. People sign in with their own GitHub account. Teams can add their own pages.

The project is still young. Today you can:

- find a run, and see its jobs, steps and logs
- start a workflow, run it again, or cancel it
- see what is deployed where, and what was there before
- ask for a deployment, and let someone else approve it
- write your own pages

A log appears when its job has ended. Until then, a link takes you to the job on GitHub.

## Try it

You need Docker, with Docker Compose. Open a terminal in this folder and run:

```sh
docker compose up --watch
```

The first start takes a few minutes. When it is ready, the log shows a link that starts the setup. Open it,
and follow the steps. You register an app, install it, and then sign in.

You don't need a GitHub account for this. The project comes with a small stand-in for GitHub, and it runs
on your own computer. It lets you sign in as Alice, Bob or Carol, without a password.

You can try approvals there too. Ask for a deployment to production as Alice. You find this on the page with
the environments of a repo. Then sign in as Bob, and approve it.

You can leave everything running while you work. When you change the web page, you see the result at once.
When you change the server, it restarts by itself. That can take a moment.

## Try it with the real GitHub

For this you need a GitHub organization, and you need to be one of its owners.

First, make a secret key. This command prints one:

```sh
openssl rand -base64 32
```

Next, create a file called `.env` in this folder. Put in the name of your organization and your key:

```sh
GITHUB_ORG=your-organization
ENCRYPTION_KEY=your-key
```

Then start everything with this command:

```sh
docker compose -f compose.yaml -f compose.github.yaml up --watch
```

Open the setup link from the log, and follow the steps. GitHub creates an app that belongs to your
organization. Only you decide which repos it can see.

GitHub also has to reach your computer, to tell it when something changes. So this opens a tunnel through a
free service from Cloudflare. You need no account for it. The tunnel leads only to two places on the server.
One takes these messages, and the other tells a deployment whether it was approved. The server checks that
each request really comes from GitHub. The page itself stays on your own computer.

The tunnel gets a new address each time you start everything. That is fine, because the server tells GitHub
about it. You don't have to do the setup again.

Sometimes the tunnel does not open. The server then waits for a minute, writes a warning to the log, and
starts without it. If you see this warning before the setup, please stop everything and start it again.
GitHub only sends these messages if the tunnel was there during the setup. If the tunnel never opens, you can
still do the setup. You then see changes when you load the page again.

The tunnel can also break later. If open pages stop updating by themselves, stop everything and start it
again.

If you did the setup before the tunnel was part of this project, please do it once more. How that works is
below, where it says what to do if you lose the key. You can keep your key.

When you are done, you can remove everything again. Delete the app on GitHub, and then run:

```sh
docker compose -f compose.yaml -f compose.github.yaml down --volumes
```

## Settings for the server

The server reads its settings from environment variables. The commands above already set what they need. You
only need this list when you host it yourself.

- `PUBLIC_URL` is the address that people open, like `https://ci.example.com`.
- `GITHUB_ORG` is the name of your GitHub organization.
- `GITHUB_TEAM` is optional. Set it to let in only the members of one team. Use the short name from the
  address of the team's page on GitHub.
- `ENCRYPTION_KEY` protects what the server stores. Keep it safe, and keep it apart from the database.
- `DATABASE_URL` is the address of your PostgreSQL database.
- `WEBHOOK_URL` is where GitHub sends its updates. You can usually leave it out. Then it is your `PUBLIC_URL`
  with `/webhooks/github` at the end.
- `FRONTEND_DIR` is the folder with the finished web page. You make it with `npm run build`, and find it in
  `packages/shell/dist`. Only people who are signed in can load the files in it.
  If you leave this out, the server shows no web page. The commands above leave it out, because they start
  the web page on its own.
- `DISABLED_ACTIONS` is optional. It switches off things that people can do here. For example,
  `run.cancel,workflow.disable` means that nobody can cancel a run or disable a workflow. The other names
  are `run.rerun`, `workflow.dispatch`, `workflow.enable`, `approval.request`, `approval.approve`,
  `approval.reject` and `approval.cancel`.
- `PORT` is the port that the server listens on. It is 4000 if you leave it out.

Only members of your organization can sign in. If you set `GITHUB_TEAM`, only members of that team can.
People in the teams below it count too. Someone who leaves loses their access here after about ten minutes.
If GitHub is down, it can take up to an hour.

Did you rename the team on GitHub? Then please change `GITHUB_TEAM` too.

GitHub remembers `PUBLIC_URL` from the setup. If you change it later, please change it in the settings of
your app on GitHub too. The server tells GitHub about a new `WEBHOOK_URL` by itself. But if there was
no such address during the setup, you have to do the setup again.

Open pages update by themselves when something changes on GitHub. For this, GitHub has to be able to reach
your server. If it can't, everything else still works. You then see changes when you load the page again.

The server keeps a record of every change that people make with it. You find it in the database, in the
table `audit_log`. It says who did what, when, and how it ended. It does not keep the values that people
type into the form for a workflow, only the names of the fields. Comments on approvals are not in this
table. They are in the table `approvals`.

If you lose the key, you have to do the setup again. Delete the app on GitHub, set a new key, and run the
server once with the word `forget-app`. In the setup for the real GitHub, the command is:

```sh
docker compose -f compose.yaml -f compose.github.yaml run --rm backend cargo run -p backend forget-app
```

After that, start the server as usual, and open the setup link from the log. If you don't want to start it
again, run the same command with `down` at the end, instead of `run` and what follows. This also closes the
tunnel.

## Approve deployments

You can require a second person for each deployment to an environment. One person asks for a deployment, and
another approves it. The approval starts the deploy workflow, and a step in the deploy job checks it. This
does not use GitHub's required reviewers, so it also works for private repos on the Team plan.

A file in the repo names the teams that can approve. The guide [Approve deployments](docs/approvals.md) covers
the setup, the settings on GitHub that it relies on, and what to do in an emergency.

## Find your way around

- `packages/shell` is the web page.
- `packages/standard-pages` holds the pages that come with it.
- `packages/sdk` is the toolkit for building your own pages.
- `examples/release-board` is a sample of what a team could build.
- `actions/check-approval` is the step for your deploy workflow.
- `crates/backend` is the server behind the page.
- `crates/github-simulator` is the stand-in for GitHub.

The web page is written in TypeScript. The server is written in Rust.

## Make it yours

You can add your own pages. You can also add to the pages that come with it, or replace them. You do this
with a plugin, which is a small package of React code.

The guide [Write a plugin](docs/plugins.md) shows you how. The file `custom-ui.json` lists the plugins that
are in use.

## Check your changes

You need Node.js and Rust. The files `.node-version` and `rust-toolchain.toml` tell you which versions.

Install the packages and start the database:

```sh
npm ci
docker compose up --detach database
```

Then run all the checks:

```sh
npm run check
```

If you changed the API, run `npm run generate` first. It updates the files that are made from the API.
Please commit those files too.

## Checks on GitHub

GitHub runs the same checks each time `main` changes.

It does not check pull requests by itself, because that uses up our free minutes. To ask for a check, add
the label `run-ci` to your pull request. If you push more commits later, remove the label and add it
again.
