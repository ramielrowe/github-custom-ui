# Write a plugin for GitHub Custom UI

This page is the entry point for writing a plugin. It is written for coding agents, and it works for people too. It says what to read, which
rules are easy to miss, and how to check the result. The guides have the details.

[GitHub Custom UI](https://github.com/ramielrowe/github-custom-ui) is a self-hosted frontend for GitHub Actions, deployments and
environments. A plugin is an npm package of React components that is built into it. It can add pages, add to the standard pages, or replace
parts of them. It uses only `@github-custom-ui/sdk`, which loads data and starts workflows as the person who is signed in.

## Start here

1. **Clone GitHub Custom UI beside your repo**, and not inside of it. The SDK is not on npm, so the clone is where you look up names and
   check your work:

   ```sh
   git clone https://github.com/ramielrowe/github-custom-ui
   ```

   If your `Dockerfile` uses a fixed `sha-<commit>` tag, check out that commit. Then read the guides
   and the SDK in the clone, because the links here lead to `main`.
2. **Read [Write a plugin][plugins]**, and then what your task needs from the tables below.
3. **Create the files**, if the repo has no plugin yet. You need `package.json`, `custom-ui.json`, `Dockerfile`, `.dockerignore` and the
   plugin itself. [Build an image from your own repo][build] shows them. If the plugin is about one repo, it can live there, beside the workflows.
4. **Check your work** [as described below](#check-your-work).

## What to read

| For                                                         | Read                                    |
| ----------------------------------------------------------- | --------------------------------------- |
| Data from workflows, and changes to workflows and formats   | [Let a plugin evolve][evolving]         |
| Values that a job reports while it runs                     | [Show live data from jobs][live-data]   |
| Deployments that need the approval of a second person       | [Approve deployments][approvals]        |
| A small plugin, with most features in one file              | [`release-board`][release-board]        |
| Lists, filters and buttons, as the standard pages do them   | [`runs.tsx`][runs] and [`run.tsx`][run] |
| A complete plugin in its own repo, with workflows and forms | [The example shop][shop]                |
| A new look for the whole app                                | [`own-look`][own-look]                  |

Look up names in the source, instead of guessing them:

| For                                                 | Look at                                                                                      |
| --------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| Everything that you can import                      | [`index.ts`][index], and [`preview.ts`][preview] for approvals                               |
| Slots, replaceable parts and their props            | [`plugin.ts`][plugin-ts]                                                                     |
| Hooks for GitHub's data, and their options          | [`data.ts`][data-ts]                                                                         |
| Hooks for artifacts, live data and your own service | [`artifacts.ts`][artifacts-ts], [`live-data.ts`][live-data-ts], [`requests.ts`][requests-ts] |
| Fields of a run, a job, a deployment and so on      | [`api.generated.ts`][api-ts]. It is long, so search for `Run: {`                             |
| Props of the shared components                      | [`ui`][ui]                                                                                   |
| Addresses that `useGitHub` can read                 | `ALLOWED` in [`github.rs`][github-rs]                                                        |
| Names of colors, fonts and corners                  | [`theme.css`][theme]                                                                         |
| Paths that are taken                                | [`standard-pages`][standard-pages], and `RESERVED` in [`registry.ts`][registry]              |

## Rules that are easy to miss

**Structure**

- From GitHub Custom UI, import only `@github-custom-ui/sdk`, and `@github-custom-ui/sdk/preview` for approvals. The preview can change in any
  version. Everything else is internal, also `@github-custom-ui/sdk/shell`.
- The default export of the package is `definePlugin(...)`. Its `id` is made of lowercase words, joined by hyphens.
- Some mistakes pass the type check and the build. The app then shows an error instead of its pages: a path or an `id` that is taken, a part that
  another plugin replaces too, capital letters in a path, except in the name of a parameter, or `navigation` for a path with
  parameters. `/x/$a` and `/x/$b` count as the same path.
- Keep `@github-custom-ui/standard-pages` in `custom-ui.json`, unless your plugins define all pages themselves. To change a standard page, use
  `replace`, and not a second page with the same path.
- All plugins share one page and one store. So start the keys of `useLoad`, CSS classes and the filters of a slot with the plugin's id.

**Data**

- Hooks for runs, deployments and so on refresh by themselves. For `useGitHub` and the steps of a running job, call `refetch` with `useRepeat`. For
  your own service, set `refetchEvery` in `useLoad`.
- Handle all states: `data` is undefined while it loads, `error` can be set, and lists have more parts while `hasMore` is true. `Load` and
  `Items` do this for you.
- Most hooks load at once, and cannot wait. If one needs a value that is still loading, such as the default branch, call it in a component
  inside `<Load>`.
- Check everything that a workflow wrote, in `parse`, and throw when it is wrong. In a public repo, a stranger's pull request can write artifacts
  and choose the title of a run.
- GitHub makes deployments too, so skip those that are not yours. But if the newest one of yours cannot be read, show an error. Otherwise,
  [an older one looks live][never-skip].
- Let the workflow decide what is allowed. Whatever the plugin checks is only for show, because people can start the workflow without it.
- Each person has an hourly limit at GitHub. Don't load artifacts or logs for each row of a long list.
- Never put a secret into a plugin. Everyone who can sign in can read its code.

**Actions**

- `run` of an action never throws. Check `result.ok`, and show `error`.
- Show a button only to people who can use it. For most actions, `access` from `useRepo` has to be `write`, `maintain` or `admin`, and `archived`
  has to be false. For a workflow, `useWorkflowForm` gives `canStart`, with the reason if not.
- Hide a button while its action has `isSwitchedOff`, and disable it while `isRunning` is true. Use `Confirm` for everything that stops,
  repeats or switches off something, and for production.

**Look**

- Use the shared components, such as `Button`, `Table` and `Field`, instead of plain elements. Use Tailwind for the layout, with the color names of
  the theme, such as `text-muted`. They work in light and dark mode.
- Write complete class names. Tailwind does not find names that are put together from pieces.
- The page can only contact addresses in `connect` of `custom-ui.json`. It shows images only from the plugin itself and from GitHub's avatars.
  Libraries that add `<style>` elements while the page runs do not work.

## Check your work

### Check the types and build

Use the Node.js version from the clone's `package.json`. In the folder that holds both repos:

```sh
cd github-custom-ui
npm ci
node packages/shell/build-ui.ts --check-types ../your-repo
node packages/shell/build-ui.ts ../your-repo /tmp/frontend
```

This also installs the dependencies of your repo. Commit its `package-lock.json`, and ignore `node_modules`.

With Docker, you need no clone for this. `docker build --pull --platform linux/amd64 --target frontend .` does both, if the `Dockerfile` has
`RUN build-ui --check-types && build-ui`.

### Look at it

The build does not open a page, so look at each one in a browser. The simulated GitHub has an example organization, `acme`, and needs no
account. It has the repos `api` and `web`. Alice is an admin, Bob can write, and Carol can only read.

With Rust, you can use it for the frontend that you just built. Start each program in a terminal of its own, in the clone:

```sh
INTERNAL_URL=http://localhost:4010 BACKEND_URL=http://localhost:4000 STATE_FILE=/tmp/github.json \
  cargo run --locked -p github-simulator
```

```sh
DATABASE_URL=sqlite:///tmp/custom-ui.db ENCRYPTION_KEY=$(openssl rand -base64 32) GITHUB_ORG=acme \
  PUBLIC_URL=http://localhost:4000 WEBHOOK_URL=http://localhost:4000/webhooks/github \
  SIMULATED_GITHUB_URL=http://localhost:4010 SIMULATED_GITHUB_INTERNAL_URL=http://localhost:4010 \
  FRONTEND_DIR=/tmp/frontend cargo run --locked -p backend
```

The second one prints a setup link. Open it, follow the steps, and sign in as Alice. Avatars don't load this way, which is normal.

After a change to the plugin, build again and reload the page. Before you restart the backend, stop both programs and delete the two files in
`/tmp`, because its key is a new one each time.

There are two other ways:

- **Copy the plugin into `examples` of the clone**, and run `npm install` there. Then the [development stack][quick-start] shows it, and
  reloads after each change. You choose your config with `CUSTOM_UI_CONFIG`. Tests with a pretend backend work there too, in
  `packages/shell/test`. They use [`open`][tests].
- **Use the real GitHub.** The example shop has [a script][start] that builds its image and starts it on your machine.

Before you call it done:

- Each page works while it loads, with no data, with an error, and for someone who can only read the repo. The simulated GitHub lacks some
  of these cases, such as your artifacts, so cover them with a test.
- It works in light and dark mode, on a narrow screen and with the keyboard.
- Names that the plugin looks for in a workflow, such as inputs, artifacts and jobs, are the same in the YAML.
- The app that runs today can handle a changed workflow, and the changed plugin can handle older data. [These questions][before-merge] help.

## Ask a person first

- Something is missing in the SDK. Say what, rather than importing its internals. New features belong in the SDK.
- The plugin needs a new address in `connect`, or another permission for the GitHub App. An owner of the organization has to accept
  a new permission.
- The plugin would replace `layout` or a shared component, or have a `theme.css`. That changes every page, also those of other teams.

## Tell the next agent

In a repo with a plugin, add this to its `AGENTS.md` or `CLAUDE.md`:

```md
Before you change the plugin, read
https://raw.githubusercontent.com/ramielrowe/github-custom-ui/main/PLUGINS.md
```

[api-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/api.generated.ts
[approvals]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/approvals.md
[artifacts-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/artifacts.ts
[before-merge]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/evolving-plugins.md#before-you-merge
[build]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/plugins.md#build-an-image-from-your-own-repo
[data-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/data.ts
[evolving]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/evolving-plugins.md
[github-rs]: https://github.com/ramielrowe/github-custom-ui/blob/main/crates/backend/src/api/github.rs
[index]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/index.ts
[live-data-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/live-data.ts
[live-data]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/live-data.md
[never-skip]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/evolving-plugins.md#never-skip-what-you-cannot-read
[own-look]: https://github.com/ramielrowe/github-custom-ui/blob/main/examples/own-look/src/index.tsx
[plugin-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/plugin.ts
[plugins]: https://github.com/ramielrowe/github-custom-ui/blob/main/docs/plugins.md
[preview]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/preview.ts
[quick-start]: https://github.com/ramielrowe/github-custom-ui/blob/main/README.md#quick-start
[registry]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/registry.ts
[release-board]: https://github.com/ramielrowe/github-custom-ui/blob/main/examples/release-board/src/index.tsx
[requests-ts]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/src/requests.ts
[run]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/standard-pages/src/run.tsx
[runs]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/standard-pages/src/runs.tsx
[shop]: https://github.com/ramielrowe-test-org/custom-ui-test
[standard-pages]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/standard-pages/src/index.tsx
[start]: https://github.com/ramielrowe-test-org/custom-ui-test/blob/main/start.sh
[tests]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/shell/test/open.tsx
[theme]: https://github.com/ramielrowe/github-custom-ui/blob/main/packages/sdk/theme.css
[ui]: https://github.com/ramielrowe/github-custom-ui/tree/main/packages/sdk/src/ui
