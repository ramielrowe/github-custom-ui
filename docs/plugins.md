# Write a plugin

A plugin is an npm package of React components that is built into the frontend. It uses only
`@github-custom-ui/sdk`. [The sample plugin](../examples/release-board/src/index.tsx) adds pages, fills
slots, replaces a page, runs an action and shows data from a workflow. This is one of its pages:

![A page with a table of repos. For each repo, it shows the commit in production and the status of the latest run](images/release-board.png)

For a larger example, look at the [example shop](https://github.com/ramielrowe-test-org/custom-ui-test). It has a plugin of its own
in a separate repo, and some of the screenshots below come from it.

Before you build more than a first page, read [Let a plugin evolve](evolving-plugins.md). It helps you choose where data lives, and
change workflows and plugins safely later.

A plugin can live in a repo of your own, and [the builder image](#build-an-image-from-your-own-repo) puts it into
the app. The SDK is not on npm yet. So your editor knows its types only when you work inside this repo, with the
plugin in `examples` or `packages`.

## Describe the plugin

The package's default export says what the plugin adds:

```tsx
import { definePage, definePlugin } from "@github-custom-ui/sdk";

export default definePlugin({
  id: "acme-releases",
  pages: [
    definePage({ path: "/releases", title: "Releases", navigation: true, component: Releases }),
    definePage({ path: "/releases/$id", title: "Release", component: Release }),
  ],
  slots: { "home.main": [LatestReleases] },
  replace: { "page.home": Welcome },
});
```

- **`pages`** adds pages. Each `$name` in a path is a parameter: `Release` gets `params.id`. Set
  `navigation` to list the page in the header.
- **`slots`** adds components to places in the standard pages. Several plugins can fill one slot.
- **`replace`** takes the place of a standard part. `layout` is the frame around every page. Only one plugin
  can replace each part. If your `run-status` shows `<RunStatus>`, it gets the standard one, so you can
  change only some cases.

Every standard page can be replaced, and some have slots. For example, `run.actions` adds a button to the
page of a run, and `repo.tabs` adds a link beside the tabs of a repo. The names of all slots and parts, with
the props that they pass, are in [`plugin.ts`](../packages/sdk/src/plugin.ts).

`<RunStatus>` and `<DeploymentStatus>` show a state in the same way as the standard pages.
[Look like the rest of the app](#look-like-the-rest-of-the-app) lists the other shared components.

List `react` and `@github-custom-ui/sdk` as peer dependencies of the package, so that the frontend has one
copy of each.

## Load and change data

Hooks such as `useRuns` load data as the signed-in person, so everyone sees only what GitHub lets them see:

```tsx
const runs = useRuns({ owner: "acme", name: "web" }, { branch: "main" });
```

`runs.data` is undefined while loading. `runs.error` says why the latest request failed, and its `message`
can be shown to the person. Lists come in parts: call `runs.loadMore()` while `runs.hasMore` is true.

The hooks also load again by themselves when something changes on GitHub, so a page needs no timer for that.
There are two exceptions. GitHub does not report the steps of a running job, and data from `useGitHub` needs a
call of `refetch`. For both, `useRepeat` calls `refetch` regularly while the person can see the page.

Switch off the button for more while `isLoadingMore` is true, because a second click can get lost.

Hooks such as `useRerun` change something. `run` never throws, so check its result:

```tsx
const rerun = useRerun();
const result = await rerun.run({ repo, runId, jobs: "failed" });
if (!result.ok) console.log(result.error.code);
```

Hide the button when `rerun.isSwitchedOff` is true. The operator has then switched that action off.

`useStartWorkflow` starts a workflow with inputs, so you can build a form of your own for it. The example shop does
this for its tests:

![A form that starts tests against staging. It has a card for each group of tests, and options for failed tests](images/shop-run-tests.png)

For data without a hook, `useGitHub` reads from a list of GitHub addresses that the backend allows. The list
is in [`github.rs`](../crates/backend/src/api/github.rs). It includes pull requests. If your GitHub App was
registered without the permission to read them, add "Pull requests: Read-only" in its settings on GitHub. Then an
owner of the organization has to accept the new permission for the installation.

**Approvals are a preview.** Their hooks are in `@github-custom-ui/sdk/preview`, and can still change in any
version. Follow the permissions in the data, such as `approval.canApprove`: `allowed` says whether to show a
button, and `reason` says why not. [Approve deployments](approvals.md) explains how approvals work.

## Show data from a workflow

A workflow can hand data to your plugin as an artifact. Write it as JSON and upload it:

```yaml
- run: ./run-tests --output results/summary.json
- uses: actions/upload-artifact@v7
  if: ${{ !cancelled() }} # also when tests fail
  with:
    name: test-results
    path: results
```

`useRunData` finds the artifact in a run and reads one file from it:

```tsx
const results = useRunData(run.repo, run.id, {
  artifact: "test-results",
  file: "summary.json",
  parse: toResults,
});
```

- **`results.data`** is null when the run has no such artifact, or not yet, or when GitHub deleted it. The data
  appears by itself when the job that uploads it ends. A file that is missing from the artifact is an error.
- **`parse`** gets the JSON, checks it, and returns it with your type. It has to throw when something is wrong.
  The error is then in `results.error`. `parse` runs once for each file, so it must not use props or state. Pick
  or filter from `results.data` afterwards.
- **Small values** work the same way. GitHub's API does not give out the outputs of jobs, so write them to a file,
  for example with `toJSON(needs.build.outputs)`.
- **Large results** load faster in pieces. Upload a small summary and a file with details for each test, all in
  one artifact. Then load a detail file only when someone opens it. The backend fetches only that part of the
  artifact.

The example shop builds its test report this way:

![A test report with 20 passed and 2 failed tests. One failed test is open, and shows the expected value, the actual value and the requests](images/shop-test-results.png)

For other text files, such as JUnit XML, `useArtifactFile` gives the text, and `useArtifactFiles` lists what is in
an artifact. Both need the artifact's ID, and wait while it is undefined:

```tsx
const artifacts = useArtifacts(run.repo, run.id, { name: "junit" });
const id = artifacts.data?.find((artifact) => !artifact.expired)?.id;
const files = useArtifactFiles(run.repo, id);
const report = useArtifactFile(run.repo, id, "unit.xml");
```

Keep these limits in mind:

- One file can have at most 10 MB. A larger one gives an `ApiError` whose `code` is `too_large`.
- Only text in UTF-8 can be read, so no images.
- GitHub deletes artifacts after 90 days by default, and when someone runs all jobs of a run again.
- Artifacts belong to a run and not to one attempt.
- Each file costs the person a few requests of GitHub's hourly limit, so don't load data for many runs at once.

Artifacts hold whatever ran in the workflow. In a public repo, that can be code from a stranger's pull request.
So check the data, and don't let it decide about something important, such as a deployment.

The workflow and the plugin rarely change at the same moment. [Change a format](evolving-plugins.md#change-a-format) explains how to
keep them working together.

## Say what is deployed

GitHub creates a deployment for each job with an `environment`. It records only the commit of the run, which can
differ from what the job deploys. When a workflow deploys several services, or a commit that it gets as an input, it
can create its own deployments through the API and describe them in `payload`:

```yaml
jobs:
  deploy:
    runs-on: ubuntu-latest
    permissions:
      deployments: write
    environment:
      name: staging
      deployment: false # The step below creates it instead.
    steps:
      - env:
          GH_TOKEN: ${{ github.token }}
          SHA: ${{ inputs.sha }}
        run: |
          jq -n --arg sha "$SHA" '{ ref: $sha, environment: "staging", task: "deploy:api",
            auto_merge: false, required_contexts: [], payload: { service: "api", version: "1.4.0" } }' |
            gh api "repos/$GITHUB_REPOSITORY/deployments" --input -
```

`deployment: false` does not work in an environment with a custom protection rule from an app.

Then add statuses to the deployment. Set `log_url` to the address of the run, so that the app can link them. Set
`auto_inactive` to false when several services share an environment. Otherwise, GitHub marks the deployments of the
other services as replaced.

`useDeployments` gives you `task` and `payload`. Check the payload like any other data. Deployments have no expiry date,
unlike artifacts, and only people and workflows with write access can create them. So your plugin will meet payloads
from long ago. [Never skip those that it cannot read](evolving-plugins.md#never-skip-what-you-cannot-read), or an older version
looks live.

The example shop deploys three services this way. Its page for staging gets the version of each service, and the pull
request that it comes from, out of the payload:

![The staging page of the example shop. A card for each service shows its version, commit and pull request](images/shop-staging.png)

## Show data while a job runs

An artifact is there only after the job has uploaded it. For values that change during the job, such as test counts or
progress, jobs can publish live data. [Show live data from jobs](live-data.md) explains the setup in the workflow.
`useLiveData` reads it, and updates by itself:

```tsx
const tests = useLiveData(run, { name: "tests", parse: toResults });
const passed = tests.data?.reduce((sum, { value }) => sum + value.passed, 0);
```

- **`tests.data`** has one item for each job that published something as `tests`, with its `jobId`, `value` and
  `updatedAt`. It is empty when there is nothing.
- **`run`** decides which attempt you get. Slots such as `run.main` pass the attempt that the page shows.
- **`parse`** works as in `useRunData`. When it throws for one job, `tests.error` says why, and `tests.data` has the
  values of the others.
- **The last value stays** when a job fails or someone cancels it, and an update can get lost. So the value can be out of
  date. Look at `run.state` before you say that something is still going on.

Any script in the job can publish anything, so treat these values like the ones from artifacts. They disappear after a
day or earlier. Put final results into an artifact, as the sample plugin does.

## Use data from your own service

`useLoad` and `useChange` do the same for data that is not from GitHub. The operator has to allow the
service's address first, as described in [Build it in](#build-it-in).

```tsx
const version = useLoad({
  key: ["acme-releases", "version", environment],
  load: async (signal) => {
    const answer = await fetch(`https://releases.example.com/${environment}`, { signal });
    if (!answer.ok) throw new Error("The release service failed");
    return (await answer.json()) as { name: string };
  },
});

const release = useChange({
  send: (name: string) => startRelease(environment, name),
  refreshes: [["acme-releases", "version"]],
});
await release.run("v2");
```

- Start each key with your plugin's id, because all plugins share one store. Put everything in it that
  `load` depends on, as plain data. Components that use the same key share one request.
- After a change, everything whose key starts with one of `refreshes` is loaded again.
- Set `when` to false while something that `load` needs is missing. Set `refetchEvery` to load again after
  some milliseconds.

The store is emptied when the person signs out. If you keep data anywhere else, keep it inside your
components, so that the next person does not see it.

## Links and filters

`Link` and `useNavigate` open pages of the app. The parameters are checked against the path:

```tsx
<Link to="/releases/$id" params={{ id: "7" }}>
  Release 7
</Link>;
```

`useFilters` keeps filters in the address, so people can reload a page or share it. The values have types:

```tsx
const filters = defineFilters({
  branch: params.text(),
  page: params.number(1),
  status: params.choice(["success", "failure"]),
  mine: params.flag(),
});

const [{ branch, status }, change] = useFilters(filters);
const runs = useRuns(repo, { branch, status });
change({ status: "failure" });
```

The whole page shares one address. If your component fills a slot, start the names of its filters with your
plugin's id, so that they don't change what the page itself shows.

A value that is missing or makes no sense becomes the default. For `params.text()`, that
includes empty text, so clearing a text field clears the filter. To link to a page with filters, use
`search={filters.write({ status: "failure" })}`.

## TanStack Query and Router

The app uses both, and the SDK's hooks and links are built on them. You don't need to install either one.
The SDK does not show their own types, so a new version of them does not break your plugin.

If you still import one of them, or a library that does, you get the app's copy and its version, whatever
version you asked for. The page never has two copies. List it as a peer dependency, and expect to change
your code when the app moves to a new major version. For TanStack Query you also need a `QueryClient` and a
provider of your own, created inside a component.

## Look like the rest of the app

The standard pages are made of shared components, and your plugin can use the same ones:

```tsx
<RepoPage repo={repo}>
  <h1>Releases</h1>
  <Items from={useReleases(repo)} empty="There are no releases yet.">
    {(releases) => (
      <Table columns={["Version", "Status"]}>
        {releases.map(({ version, isLive }) => (
          <Row key={version}>
            <Cell>{version}</Cell>
            <Cell>
              <Status tone={isLive ? "success" : "neutral"}>{isLive ? "Live" : "Old"}</Status>
            </Cell>
          </Row>
        ))}
      </Table>
    )}
  </Items>
</RepoPage>;
```

- **Actions:** `Button`, `Confirm`, `Menu`
- **Forms:** `Field`, `Input`, `Select`, `Textarea`, `Checkbox`, `TextFilter`
- **Content:** `Table`, `Row`, `Cell`, `Card`, `Tabs`, `Tab`, `Dialog`
- **Loading and errors:** `Load`, `Items`, `Loading`, `Problem`, `Alert`
- **Facts:** `Status`, `PersonName`, `CommitLink`, `TimeAgo`, `Duration`
- **Pages about a repo:** `RepoPage` adds the tabs of the repo. To put your page beside them, fill the slot
  `repo.tabs` with a `Tab`.

Use `Confirm` for a button that stops, repeats or switches off something.

### Tailwind

For layout and for your own components, use the classes of [Tailwind CSS 4](https://tailwindcss.com). There is
nothing to install or set up. The build finds the classes in the folder of your package. It only finds complete
names, so don't put a name together from pieces.

The colors have names, such as `bg-raised`, `text-muted` and `border-accent`. They follow the theme of the app,
and the light or dark mode of the person. [`theme.css`](../packages/sdk/theme.css) lists them, with the fonts and
corners. Tailwind's own colors work too.

`Button`, `Card`, `Row`, `Cell` and the components for forms, apart from `TextFilter`, take a `className` for their
place on the page, such as `mt-4`. Around the others, put an element of your own. Don't use classes to change how
shared components look, because one class does not reliably win over another. To change them, replace them as
described below.

Tailwind removes the browser's own styles, so a plain `<button>` or `<ul>` looks like text. Headings and links
have a standard style.

### Normal CSS

You can also import CSS files. They win over everything else, and every color of the theme is a variable, such as
`var(--color-accent)`. They apply to the whole app, so start your class names with your plugin's id, and don't
write rules for plain elements such as `table`.

Libraries that add `<style>` elements while the page runs do not work, because the content security policy
blocks them.

## Give the whole app your own look

One plugin can change how everything looks, including the standard pages and the pages of other plugins.
[The sample](../examples/own-look/src/index.tsx) does this:

![The standard list of runs in a dark theme with a monospace font, square corners and a sidebar](images/own-look.png)

There are four steps, and you can stop after any of them:

1. **Change the theme.** Put a `theme.css` beside the `package.json` of your plugin. It can change every color,
   font and corner, and add names of your own:

   ```css
   @theme {
     --color-accent: #b4005a;
     --radius-control: 0;
     --color-brand: #3a0ca3; /* gives you bg-brand and text-brand */
   }
   ```

   For a dark mode, use `light-dark(#b4005a, #ff7ab8)`. For only one of the two, set `color-scheme` on `:root`,
   like the sample does. If several plugins change the same name, the last one in `custom-ui.json` wins.

2. **Replace shared components.** `replace: { "ui.button": MyButton }` changes the button on every page. Each
   shared component in the lists above has such a name, apart from `TextFilter`, `Load`, `Items`, `Problem`,
   `CommitLink`, `TimeAgo` and `Duration`. Pass on all props that you don't use yourself, including `ref`.
   Otherwise, labels, menus and the keyboard stop working. A table inside another table keeps the standard look.

3. **Replace the layout.** `layout` is everything around a page: the header, the navigation and the button to sign
   out. `useNavigation`, `useSession` and `useAppTitle` give you what belongs there. Show
   `<Slot name="header.end" props={{}} />` too, so that other plugins can still add to it. `repo-page` is the frame
   of the pages about a repo.

4. **Replace pages.** Each standard page has a name, such as `page.home`. `page.not-found` is for addresses that
   lead nowhere. If you want none of the standard pages, leave `@github-custom-ui/standard-pages` out of
   `custom-ui.json` and define your own.

The operator sets the name of the app with `title` in `custom-ui.json`. For an icon, show
`<link rel="icon" href={icon} />` in your layout.

Three things stay as they are. The sign-in page and the setup pages come from the backend, because nobody may see
anything of a plugin before they sign in. The message about plugins that do not fit together is fixed too.

## Build it in

The operator lists plugins in `custom-ui.json`, in the order in which they fill slots:

```json
{
  "plugins": ["@github-custom-ui/standard-pages", "@acme/releases"],
  "connect": ["https://releases.example.com"]
}
```

`connect` lists other services that plugins call. The browser blocks requests to any other address. An optional
`title` changes the name of the app in the header and in the browser tab.

To try the sample plugin, run:

```sh
CUSTOM_UI_CONFIG=examples/release-board/custom-ui.json docker compose up --watch
```

[`examples/own-look`](../examples/own-look) has a `custom-ui.json` too.

The tests in `packages/shell/test` show how to test a plugin with a pretend backend.

### Build an image from your own repo

Two images are published when the app changes. One is the finished app. The other one, with `-builder` in
its name, builds the frontend. With both, you need no fork, and you don't compile the backend.

Put a `custom-ui.json` in your repo. Both keys are required, and `connect` is empty if the plugin calls no other service:

```json
{
  "plugins": ["@github-custom-ui/standard-pages", "@acme/releases"],
  "connect": []
}
```

Also add this `Dockerfile`:

```dockerfile
ARG VERSION=main

FROM ghcr.io/ramielrowe/github-custom-ui-builder:${VERSION} AS frontend
COPY . .
RUN build-ui

FROM ghcr.io/ramielrowe/github-custom-ui:${VERSION}
COPY --from=frontend /srv/frontend /srv/frontend
```

Add `node_modules` to `.dockerignore`. The `package.json` can be the one of your plugin:

```json
{
  "name": "@acme/releases",
  "private": true,
  "type": "module",
  "exports": "./src/index.tsx",
  "dependencies": { "date-fns": "^4.1.0" },
  "peerDependencies": { "@github-custom-ui/sdk": "*", "react": "^19.3.1" },
  "peerDependenciesMeta": { "@github-custom-ui/sdk": { "optional": true } }
}
```

- The SDK has to be optional here, because npm cannot download it. The builder has it.
- For several plugins, use npm workspaces. Plugins from a registry work too, as normal dependencies.
- `build-ui` installs your dependencies, and follows your `package-lock.json` if there is one. It does not check
  types. `build-ui --check-types` checks them and builds nothing. To do both in the `Dockerfile`, write
  `RUN build-ui --check-types && build-ui`.
- `main` is the newest version, and can change at any time. To choose when you update, set `VERSION` to one
  of the `sha-` tags from the [list of images](https://github.com/ramielrowe/github-custom-ui/pkgs/container/github-custom-ui).
  Both images have the same tags, and have to match.
- The images are for `linux/amd64`. On another machine, such as a Mac with Apple Silicon, build and run yours with
  `--platform linux/amd64`.
- If you only want to change the `title`, a repo with `custom-ui.json` and the `Dockerfile` is enough.

### Review plugins

A plugin can do anything in the app that the person viewing the page can do, so review it like any other
production code.

## Who can see your plugin

`npm run build` puts the finished frontend in `packages/shell/dist`. Set `FRONTEND_DIR` to that folder, and
the backend serves it, but only to people who are signed in.

Everyone else gets a small sign-in page from the backend. It has no JavaScript, and nothing from a plugin.
Every other address of the frontend leads to that page, whether it exists or not. So nobody can find out
which plugins or pages there are. Browsers and proxies are told not to keep a copy of any file.

People who leave your organization on GitHub lose the files too, within about ten minutes.
If GitHub cannot be reached, it can take up to an hour.

Don't serve that folder from anywhere else, such as a web server or a content delivery network. It would
give the files to everyone.

The development server gives its files to everyone who can reach it. It is for your own computer only.
