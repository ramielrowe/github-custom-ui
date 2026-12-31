# Write a plugin

A plugin is an npm package of React components that is built into the frontend. It uses only
`@github-custom-ui/sdk`. [The sample plugin](../examples/release-board/src/index.tsx) adds pages, fills
slots, replaces a page, runs an action and shows data from a workflow.

The SDK is not published yet, so for now a plugin has to live in this repo, in `examples` or `packages`.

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
call of `refetch`.

Switch off the button for more while `isLoadingMore` is true, because a second click can get lost.

Hooks such as `useRerun` change something. `run` never throws, so check its result:

```tsx
const rerun = useRerun();
const result = await rerun.run({ repo, runId, jobs: "failed" });
if (!result.ok) console.log(result.error.code);
```

Hide the button when `rerun.isSwitchedOff` is true. The operator has then switched that action off.

For data without a hook, `useGitHub` reads from a list of GitHub addresses that the backend allows. The list
is in [`github.rs`](../crates/backend/src/api/github.rs).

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

## Styles

Import normal CSS files. They win over the standard styles, and can use or change the colors in
[`shell.css`](../packages/shell/src/shell.css), such as `var(--accent)`. Libraries that add `<style>`
elements while the page runs do not work, because the content security policy blocks them.

## Build it in

The operator lists plugins in `custom-ui.json`, in the order in which they fill slots:

```json
{
  "plugins": ["@github-custom-ui/standard-pages", "@acme/releases"],
  "connect": ["https://releases.example.com"]
}
```

`connect` lists other services that plugins call. The browser blocks requests to any other address.

The operator then builds the image as described in [Deploy](../README.md#deploy).

To try the sample plugin, run:

```sh
CUSTOM_UI_CONFIG=examples/release-board/custom-ui.json docker compose up --watch
```

The tests in `packages/shell/test` show how to test a plugin with a pretend backend.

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
