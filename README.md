# GitHub Custom UI

GitHub Custom UI is a web page for your GitHub Actions, deployments and environments. You host it
yourself, and you can shape it to fit your team. People sign in with their own GitHub account. Teams can
add their own pages.

The project is still young. Today you can start it and look around, but you can't sign in yet.

## Try it

You need Docker. Open a terminal in this folder and run:

```sh
docker compose up --watch
```

The first start takes a few minutes. When it is ready, open <http://localhost:5173>.

You don't need a GitHub account for this. The project comes with a small stand-in for GitHub, and it runs
on your own computer.

You can leave it running while you work. When you change the code, the page updates by itself.

## Find your way around

- `packages/shell` is the web page.
- `packages/sdk` is the toolkit for building your own pages.
- `crates/backend` is the server behind the page.
- `crates/github-simulator` is the stand-in for GitHub.

The web page is written in TypeScript. The server is written in Rust.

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
