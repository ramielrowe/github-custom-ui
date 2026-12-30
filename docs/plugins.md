# Write a plugin

A plugin is an npm package of React components that is built into the frontend. It uses only
`@github-custom-ui/sdk`. [The sample plugin](../examples/release-board/src/index.tsx) adds pages, fills a
slot, replaces a page and runs an action.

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

The names of all slots and parts, with the props that they pass, are in
[`plugin.ts`](../packages/sdk/src/plugin.ts).

List `react` and `@github-custom-ui/sdk` as peer dependencies of the package, so that the frontend has one
copy of each.

## Load and change data

Hooks such as `useRuns` load data as the signed-in person, so everyone sees only what GitHub lets them see:

```tsx
const runs = useRuns({ owner: "acme", name: "web" }, { branch: "main" });
```

`runs.data` is undefined while loading. `runs.error` says why the latest request failed, and its `message`
can be shown to the person. Lists come in parts: call `runs.loadMore()` while `runs.hasMore` is true.

Hooks such as `useRerun` change something. `run` never throws, so check its result:

```tsx
const rerun = useRerun();
const result = await rerun.run({ repo, runId, jobs: "failed" });
if (!result.ok) console.log(result.error.code);
```

Hide the button when `rerun.isSwitchedOff` is true. The operator has then switched that action off.

For data without a hook, `useGitHub` reads from a list of GitHub addresses that the backend allows.

For data from your own service, use what you like. Keep it inside your components, not in a variable of the
module. Then it goes away when the person signs out, and the next person does not see it.

**Approvals are a preview.** Their hooks are in `@github-custom-ui/sdk/preview`, and can still change in any
version.

## Links and styles

Use `Link`, `useNavigate` and `useSearchParams` from the SDK to move between pages of the app.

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

To try the sample plugin, run:

```sh
CUSTOM_UI_CONFIG=examples/release-board/custom-ui.json docker compose up --watch
```

The backend can sign people in, but it does not have any data yet. The tests in
`packages/shell/test/app.test.tsx` show the sample plugin with a pretend backend.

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
