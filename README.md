# GitHub Custom UI

GitHub Custom UI will be a web page for your GitHub Actions, deployments and environments. You will host
it yourself, and shape it to fit your team. People will sign in with their own GitHub account. Teams will
be able to add their own pages.

The project is still young. Today you can start it, and you can write your own pages. You can't sign in
yet, so for now you will only see the sign-in page.

## Try it

You need Docker, with Docker Compose. Open a terminal in this folder and run:

```sh
docker compose up --watch
```

The first start takes a few minutes. When it is ready, open <http://localhost:5173>.

You don't need a GitHub account for this. The project comes with a small stand-in for GitHub, and it runs
on your own computer. The page does not use it yet.

You can leave everything running while you work. When you change the web page, you see the result at once.
When you change the server, it restarts by itself. That can take a moment.

## Find your way around

- `packages/shell` is the web page.
- `packages/standard-pages` holds the pages that come with it.
- `packages/sdk` is the toolkit for building your own pages.
- `examples/release-board` is a sample of what a team could build.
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
