// @vitest-environment jsdom
import releaseBoard from "@github-custom-ui/example-release-board";
import {
  defineFilters,
  definePage,
  definePlugin,
  Link,
  type Plugin,
  params,
  type Repo,
  type Run,
  RunStatus,
  useChange,
  useFilters,
  useLoad,
  useRuns,
  useSearchParams,
  useStartWorkflow,
} from "@github-custom-ui/sdk";
import { createClient, createRegistry } from "@github-custom-ui/sdk/shell";
import standard from "@github-custom-ui/standard-pages";
import {
  focusManager,
  onlineManager,
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, expectTypeOf, test, vi } from "vitest";
import { App } from "../src/app.tsx";

const alice = { id: 1, login: "alice", avatarUrl: "https://avatars.githubusercontent.com/u/1" };
const signedIn = { status: "signed_in", person: alice, organization: "acme", disabledActions: [] };
const web: Repo = {
  id: 1,
  owner: "acme",
  name: "web",
  access: "write",
  archived: false,
  defaultBranch: "main",
  private: true,
  url: "https://github.com/acme/web",
};
const run: Run = {
  id: 7,
  repo: { owner: "acme", name: "web" },
  title: "Deploy",
  state: "completed",
  conclusion: "failure",
  attempt: 1,
  attemptStartedBy: alice,
  startedBy: alice,
  branch: "main",
  createdAt: "2026-12-30T12:00:00Z",
  startedAt: "2026-12-30T12:00:00Z",
  completedAt: "2026-12-30T12:01:00Z",
  event: "push",
  number: 1,
  sha: "0123456789012345678901234567890123456789",
  url: "https://github.com/acme/web/actions/runs/7",
  workflowId: 3,
  workflowName: "Deploy",
};

const page = (...items: unknown[]) => Response.json({ items, nextCursor: null });
const failure = (code: string, status: number) =>
  Response.json({ error: { code, message: `Because of ${code}`, retryAt: null } }, { status });

type Backend = Record<string, (request: Request) => Response | Promise<Response>>;

/** Opens the app at an address. The backend answers by method and path, and records what it was asked. */
function open(address: string, plugins: Plugin[], answers: Backend = {}) {
  window.history.replaceState(null, "", address);
  const backend: Backend = {
    "GET /session": () => Response.json(signedIn),
    "GET /repos": () => page(web),
    "GET /repos/acme/web/runs": () => page(run),
    "GET /repos/acme/web/deployments": () => page(),
    ...answers,
  };
  const requests: Request[] = [];
  const api = createClient(async (input) => {
    const request = input as Request;
    requests.push(request.clone());
    const name = `${request.method} ${new URL(request.url).pathname.replace("/api/v1", "")}`;
    return backend[name]?.(request) ?? failure("not_implemented", 501);
  });
  const left: string[] = [];
  const leaveFor = (address: string) => left.push(address);
  render(<App api={api} registry={createRegistry(plugins)} leaveFor={leaveFor} />);
  const asked = (name: string) =>
    requests.filter(
      ({ method, url }) => `${method} ${new URL(url).pathname.replace("/api/v1", "")}` === name,
    );
  return { asked, left };
}

beforeEach(() => {
  window.scrollTo = () => {};
});
afterEach(() => {
  focusManager.setFocused(undefined);
  onlineManager.setOnline(true);
  cleanup();
  vi.restoreAllMocks();
});

test("leaves for the backend's sign-in page, and comes back to the same page", async () => {
  const { asked, left } = open("/releases?a=b", [standard], {
    "GET /session": () => Response.json({ status: "signed_out" }),
  });
  await screen.findByText("You are signed out.");
  expect(left).toEqual(["/auth/signed-out?returnTo=%2Freleases%3Fa%3Db"]);
  expect(asked("GET /session")[0]?.headers.has("x-custom-ui")).toBe(true);
  expect(asked("GET /repos")).toEqual([]);
});

test("says when the backend fails", async () => {
  open("/", [standard], { "GET /session": () => failure("internal", 500) });
  expect((await screen.findByRole("alert")).textContent).toBe("Because of internal");
});

test("shows the standard pages", async () => {
  open("/", [standard]);
  expect((await screen.findByRole("link", { name: "acme/web" })).getAttribute("href")).toBe(web.url);
  expect(document.title).toBe("Home · GitHub Custom UI");
  expect(screen.getByText("alice")).toBeTruthy();
});

test("a plugin adds a page, fills a slot and replaces a page", async () => {
  const { asked } = open("/", [standard, releaseBoard]);
  expect(await screen.findByRole("heading", { name: "Hello alice" })).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Repos" })).toBeNull();
  expect(screen.getByRole("banner").textContent).toContain("acme");

  fireEvent.click(screen.getByRole("link", { name: "Releases" }));
  expect(await screen.findByText("Failed")).toBeTruthy();
  expect(screen.getByRole("link", { name: "Releases" }).getAttribute("aria-current")).toBe("page");

  fireEvent.click(screen.getByRole("link", { name: "web" }));
  expect(await screen.findByRole("heading", { name: "acme/web" })).toBeTruthy();
  expect(window.location.pathname).toBe("/releases/acme/web");
  expect(asked("GET /repos/acme/web/runs")).toHaveLength(1);
});

test("an action is sent, and the data it changed is loaded again", async () => {
  const { asked } = open("/releases/acme/web", [releaseBoard], {
    "POST /repos/acme/web/runs/7/rerun": () => new Response(null, { status: 204 }),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Run again" }));
  await waitFor(() => expect(asked("GET /repos/acme/web/runs")).toHaveLength(2));
  const [sent] = asked("POST /repos/acme/web/runs/7/rerun");
  expect(await sent?.json()).toEqual({ jobs: "all" });
});

test("an action that fails says why", async () => {
  open("/releases/acme/web", [releaseBoard], {
    "POST /repos/acme/web/runs/7/rerun": () => failure("forbidden", 403),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Run again" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Because of forbidden");
});

test("plugins know which actions the operator switched off", async () => {
  open("/releases/acme/web", [releaseBoard], {
    "GET /session": () => Response.json({ ...signedIn, disabledActions: ["run.rerun"] }),
  });
  expect(await screen.findByText("Failed")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Run again" })).toBeNull();
});

test("a broken plugin leaves the rest of the page alone", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const broken = definePlugin({
    id: "broken",
    slots: {
      "home.main": [
        () => {
          throw new Error("Broken");
        },
        () => <p>Still here</p>,
      ],
    },
  });
  open("/", [standard, broken]);
  expect((await screen.findByRole("alert")).textContent).toContain("broken");
  expect(screen.getByText("Still here")).toBeTruthy();
  expect(await screen.findByRole("link", { name: "acme/web" })).toBeTruthy();
});

test("a page that failed works again for another address", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const picky = definePlugin({
    id: "picky",
    pages: [
      definePage({
        path: "/number/$n",
        title: "Number",
        component: ({ params }) => {
          if (params.n === "1") throw new Error("Not this one");
          return <p>Number {params.n}</p>;
        },
      }),
    ],
  });
  open("/number/2", [picky]);
  expect(await screen.findByText("Number 2")).toBeTruthy();
  window.history.pushState(null, "", "/number/1");
  fireEvent.popState(window);
  expect(await screen.findByRole("alert")).toBeTruthy();
  window.history.back();
  expect(await screen.findByText("Number 2")).toBeTruthy();
});

test("signing out hides the data, and the next person starts without it", async () => {
  let session: object = signedIn;
  const { asked, left } = open("/", [standard], {
    "GET /session": () => Response.json(session),
    "DELETE /session": () => new Response(null, { status: 204 }),
    "GET /repos": () => (session === signedIn ? page(web) : new Promise<Response>(() => {})),
  });
  await screen.findByRole("link", { name: "acme/web" });

  // Someone else signed in, in another tab.
  session = { ...signedIn, person: { ...alice, id: 2, login: "bob" } };
  fireEvent(window, new Event("visibilitychange"));
  expect(await screen.findByText("bob")).toBeTruthy();
  expect(screen.queryByRole("link", { name: "acme/web" })).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
  expect(await screen.findByText("You are signed out.")).toBeTruthy();
  expect(asked("DELETE /session")).toHaveLength(1);
  expect(left).toEqual(["/auth/signed-out?returnTo=%2F"]);
});

test("asks to sign in again when the session has ended", async () => {
  let session: object = signedIn;
  open("/", [standard], {
    "GET /session": () => Response.json(session),
    "GET /repos": () => {
      session = { status: "signed_out" };
      return failure("not_signed_in", 401);
    },
  });
  expect(await screen.findByText("You are signed out.")).toBeTruthy();
});

test("the page changes when the backend says that someone else is signed in", async () => {
  let person = alice;
  const { asked } = open("/", [standard], {
    "GET /session": () => Response.json({ ...signedIn, person }),
    "GET /repos": (request) => {
      // Bob signed in from a window that did not tell this one.
      person = { ...alice, id: 2, login: "bob" };
      return request.headers.get("x-custom-ui-person") === "2" ? page(web) : failure("person_changed", 409);
    },
  });
  expect(await screen.findByText("bob")).toBeTruthy();
  await screen.findByRole("link", { name: "acme/web" });
  expect(asked("GET /repos").map(({ headers }) => headers.get("x-custom-ui-person"))).toEqual(["1", "2"]);
});

test("a list grows by its next part, with the same filters", async () => {
  const Runs = () => {
    const runs = useRuns(web, { branch: "main" });
    return (
      <button type="button" onClick={runs.loadMore}>
        {runs.data?.map(({ title }) => title).join()} {String(runs.hasMore)}
      </button>
    );
  };
  const { asked } = open(
    "/list",
    [{ id: "list", pages: [{ path: "/list", title: "List", component: Runs }] }],
    {
      "GET /repos/acme/web/runs": ({ url }) =>
        new URL(url).searchParams.has("cursor")
          ? page({ ...run, title: "Second" })
          : Response.json({ items: [{ ...run, title: "First" }], nextCursor: "next" }),
    },
  );
  fireEvent.click(await screen.findByRole("button", { name: "First true" }));
  expect(await screen.findByRole("button", { name: "First,Second false" })).toBeTruthy();
  expect(asked("GET /repos/acme/web/runs").map(({ url }) => new URL(url).search)).toEqual([
    "?branch=main",
    "?branch=main&cursor=next",
  ]);
});

test("search parameters stay text, and changing them does not scroll", async () => {
  const Filter = () => {
    const [search, change] = useSearchParams();
    return (
      <button type="button" onClick={() => change({ branch: "true", page: undefined })}>
        {JSON.stringify(search)}
      </button>
    );
  };
  open("/filter?branch=1&page=2", [
    { id: "filter", pages: [{ path: "/filter", title: "Filter", component: Filter }] },
  ]);
  const button = await screen.findByRole("button", { name: '{"branch":"1","page":"2"}' });
  const scrollTo = vi.spyOn(window, "scrollTo");
  fireEvent.click(button);
  expect(await screen.findByRole("button", { name: '{"branch":"true"}' })).toBeTruthy();
  expect(window.location.search).toBe("?branch=true");
  expect(scrollTo).not.toHaveBeenCalled();
});

test("each of several actions at once gets its own result", async () => {
  const results: unknown[] = [];
  const Start = () => {
    const start = useStartWorkflow();
    const all = async () => {
      const started = [1, 2].map((workflowId) => start.run({ repo: web, workflowId, ref: "main" }));
      results.push(...(await Promise.all(started)));
    };
    return (
      <button type="button" onClick={all}>
        Start all
      </button>
    );
  };
  open("/start", [{ id: "start", pages: [{ path: "/start", title: "Start", component: Start }] }], {
    "POST /repos/acme/web/workflows/1/dispatch": () => failure("conflict", 409),
    "POST /repos/acme/web/workflows/2/dispatch": () => Response.json({ runId: 8 }),
  });
  fireEvent.click(await screen.findByRole("button", { name: "Start all" }));
  await waitFor(() => expect(results).toHaveLength(2));
  expect(results).toMatchObject([
    { ok: false, error: { code: "conflict" } },
    { ok: true, data: { runId: 8 } },
  ]);
});

test("signing in never leads to another site", async () => {
  const { left } = open(`${window.location.origin}//evil.example/a`, [standard], {
    "GET /session": () => Response.json({ status: "signed_out" }),
  });
  await screen.findByText("You are signed out.");
  expect(left).toEqual(["/auth/signed-out?returnTo=%2Fevil.example%2Fa"]);
});

test("a request that failed in a hidden tab is sent again when the person returns", async () => {
  let reachable = false;
  const { asked } = open("/", [standard], {
    "GET /repos": () => (reachable ? page(web) : failure("github_unavailable", 502)),
  });
  await screen.findByText("alice");
  focusManager.setFocused(false);
  await waitFor(() => expect(asked("GET /repos")).toHaveLength(1));
  // Long enough for the first repeat, which has to wait for the person.
  await new Promise((resolve) => setTimeout(resolve, 1200));
  expect(asked("GET /repos")).toHaveLength(1);
  reachable = true;
  focusManager.setFocused(true);
  expect(await screen.findByRole("link", { name: "acme/web" })).toBeTruthy();
});

test("data loads once the person is back online", async () => {
  onlineManager.setOnline(false);
  const { asked } = open("/", [standard]);
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(asked("GET /session")).toHaveLength(0);
  onlineManager.setOnline(true);
  expect(await screen.findByRole("link", { name: "acme/web" })).toBeTruthy();
});

test("a check that was on its way does not undo signing out", async () => {
  let answer = (_: Response) => {};
  let checks = 0;
  open("/", [standard], {
    "GET /session": () => {
      checks += 1;
      if (checks === 1) return Response.json(signedIn);
      return new Promise<Response>((resolve) => {
        answer = resolve;
      });
    },
    "DELETE /session": () => new Response(null, { status: 204 }),
  });
  await screen.findByText("alice");
  fireEvent(window, new Event("visibilitychange"));
  await waitFor(() => expect(checks).toBe(2));
  fireEvent.click(screen.getByRole("button", { name: "Sign out" }));
  await screen.findByText("You are signed out.");
  answer(Response.json(signedIn));
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(screen.getByText("You are signed out.")).toBeTruthy();
});

test("tabs tell each other who is signed in", async () => {
  const heard: unknown[] = [];
  const otherTab = new BroadcastChannel("custom-ui-session");
  otherTab.onmessage = ({ data }) => heard.push(data);
  let session: object = signedIn;
  open("/", [standard], { "GET /session": () => Response.json(session) });
  await screen.findByText("alice");
  session = { ...signedIn, person: { ...alice, id: 2, login: "bob" } };
  otherTab.postMessage(2);
  expect(await screen.findByText("bob")).toBeTruthy();
  // Each tab says whom it shows, so that the others can do the same.
  await waitFor(() => expect(heard).toEqual([1, 2]));
  otherTab.close();
});

test("a plugin's own queries never reach the shell's", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const Own = () => <p>{useQuery({ queryKey: ["mine"], queryFn: () => "mine" }).data}</p>;
  const WithProvider = () => {
    const [client] = useState(() => new QueryClient());
    return (
      <QueryClientProvider client={client}>
        <Own />
      </QueryClientProvider>
    );
  };
  open("/", [standard, { id: "own", slots: { "home.main": [Own, WithProvider] } }]);
  expect(await screen.findByText("mine")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toContain("own");
  expect(screen.getByText("alice")).toBeTruthy();
});

test("a replaced part recovers when its props or the search change", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const Picky = ({ conclusion }: { conclusion: string | null }) => {
    if (conclusion === null) throw new Error("Not this one");
    return <p>Fine</p>;
  };
  const Page = () => {
    const [search, change] = useSearchParams();
    if (search.page === "broken") throw new Error("Not this page");
    return (
      <>
        <RunStatus state="completed" conclusion={search.done ? "success" : null} />
        <button type="button" onClick={() => change({ done: "yes" })}>
          Finish
        </button>
      </>
    );
  };
  open("/part?page=broken", [
    { id: "a", pages: [{ path: "/part", title: "Part", component: Page, navigation: true }] },
    { id: "b", replace: { "run-status": Picky } },
  ]);
  expect((await screen.findByRole("alert")).textContent).toContain("“a”");
  fireEvent.click(screen.getByRole("link", { name: "Part" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("“b”"));
  fireEvent.click(screen.getByRole("button", { name: "Finish" }));
  expect(await screen.findByText("Fine")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a replacement can fall back to the standard part", async () => {
  open("/", [
    standard,
    { id: "a", slots: { "home.main": [() => <RunStatus state="running" conclusion={null} />] } },
    {
      id: "b",
      replace: {
        "run-status": (props) => (
          <b>
            Now: <RunStatus {...props} />
          </b>
        ),
      },
    },
  ]);
  expect((await screen.findByText("Running")).parentElement?.textContent).toBe("Now: Running");
});

test("a filter is kept in the address and used for the request", async () => {
  const { asked } = open("/releases/acme/web", [releaseBoard]);
  fireEvent.click(await screen.findByRole("checkbox", { name: "Only failed runs" }));
  await waitFor(() => expect(asked("GET /repos/acme/web/runs")).toHaveLength(2));
  expect(window.location.search).toBe("?failed=true");
  expect(new URL(asked("GET /repos/acme/web/runs")[1]?.url ?? "").search).toBe("?status=failure");
  fireEvent.click(screen.getByRole("checkbox"));
  await waitFor(() => expect(window.location.search).toBe(""));
});

test("filters have types, and ignore text that makes no sense", async () => {
  const filters = defineFilters({
    branch: params.text(),
    page: params.number(1),
    order: params.choice(["new", "old"], "new"),
  });
  const Page = () => {
    const [values, change] = useFilters(filters);
    return (
      <>
        <p>{JSON.stringify(values)}</p>
        <button type="button" onClick={() => change({ page: 3 })}>
          Page 3
        </button>
        <Link to="/list" search={filters.write({ branch: "1", page: 1, order: "old" })}>
          Old
        </Link>
      </>
    );
  };
  open("/list?page=many&order=__proto__&other=x", [
    { id: "list", pages: [{ path: "/list", title: "List", component: Page }] },
  ]);
  expect(await screen.findByText('{"page":1,"order":"new"}')).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Page 3" }));
  expect(await screen.findByText('{"page":3,"order":"new"}')).toBeTruthy();
  expect(window.location.search).toBe("?page=3&order=__proto__&other=x");
  fireEvent.click(screen.getByRole("link", { name: "Old" }));
  expect(await screen.findByText('{"branch":"1","page":1,"order":"old"}')).toBeTruthy();
  expect(window.location.search).toBe("?branch=1&order=old");
});

test("a plugin loads and changes its own data, which goes away with the person", async () => {
  let session: object = signedIn;
  let version = 1;
  const loads: string[] = [];
  const Version = () => {
    const current = useLoad({
      key: ["own", "version"],
      load: async () => {
        loads.push("version");
        if (version === 3) throw new Error("No version 3");
        // The next person has to wait, so that old data would show.
        return session === signedIn ? version : new Promise<number>(() => {});
      },
    });
    const waiting = useLoad({
      key: ["own", "waiting"],
      load: async () => loads.push("waiting"),
      when: false,
    });
    const release = useChange({
      send: async (next: number) => {
        version = next;
        if (next === 3) throw new Error("Not sent");
      },
      refreshes: [["own"]],
    });
    return (
      <>
        <p>
          Version {current.data} {current.error?.message} {release.error?.message} {String(waiting.isLoading)}
        </p>
        <button type="button" onClick={() => release.run(version + 1)}>
          Release
        </button>
      </>
    );
  };
  open("/", [standard, { id: "own", slots: { "home.main": [Version, Version] } }], {
    "GET /session": () => Response.json(session),
  });
  await waitFor(() => expect(screen.getAllByText("Version 1 false")).toHaveLength(2));
  expect(loads).toEqual(["version"]);

  const release = () => fireEvent.click(screen.getAllByRole("button", { name: "Release" })[0] as HTMLElement);
  release();
  await waitFor(() => expect(screen.getAllByText("Version 2 false")).toHaveLength(2));
  release();
  expect(await screen.findByText("Version 2 No version 3 Not sent false")).toBeTruthy();
  expect(loads).toEqual(["version", "version", "version"]);

  session = { ...signedIn, person: { ...alice, id: 2, login: "bob" } };
  version = 4;
  fireEvent(window, new Event("visibilitychange"));
  expect(await screen.findByText("bob")).toBeTruthy();
  expect(screen.getAllByText("Version false")).toHaveLength(2);
});

test("a cleared field leaves the address, and names of built-in functions are only names", () => {
  const filters = defineFilters({
    constructor: params.text(),
    size: params.number(),
    title: params.text("none"),
  });
  expect(filters.read({})).toEqual({ constructor: undefined, size: undefined, title: "none" });
  expect(filters.read({ constructor: "", size: "", title: "" })).toEqual({
    constructor: undefined,
    size: undefined,
    title: "",
  });
  expect(filters.write({ size: 0 } as object)).toEqual({ size: "0" });
  expect(filters.write({ constructor: "", size: Number.NaN, title: "" })).toEqual({ title: "" });
});

test("the SDK refuses filters and keys with the wrong types", () => {
  const filters = defineFilters({ page: params.number(1), only: params.choice(["a", "b"]) });
  expectTypeOf(filters.read({})).toEqualTypeOf<{ page: number; only: "a" | "b" | undefined }>();
  // @ts-expect-error: not one of the choices
  filters.write({ only: "c" });
  // @ts-expect-error: not a number
  filters.write({ page: "2" });
  // @ts-expect-error: the default is not one of the choices
  params.choice(["a", "b"], "c");
  const load = async () => 1;
  // @ts-expect-error: a key needs at least the plugin's id
  expectTypeOf(useLoad<number>).toBeCallableWith({ key: [], load });
  // @ts-expect-error: nothing is null, not undefined
  expectTypeOf(useLoad).toBeCallableWith({ key: ["own"], load: async () => undefined });
  // @ts-expect-error: every `Set` has the same JSON
  expectTypeOf(useLoad<number>).toBeCallableWith({ key: ["own", new Set([1])], load });
});

test("a plugin's own data is apart from the SDK's, and its mistakes stay readable", async () => {
  const signals: AbortSignal[] = [];
  const sent: unknown[][] = [];
  const results: unknown[] = [];
  let loads = 0;
  const Own = () => {
    // The same name as the SDK's list of repos.
    const own = useLoad({
      key: ["repos", {}],
      load: async () => {
        loads += 1;
        return loads;
      },
      refetchEvery: 20,
    });
    const text = useLoad({ key: ["own", "text"], load: () => Promise.reject("Just text") });
    const nothing = useLoad({ key: ["own", "nothing"], load: () => Promise.reject() });
    const object = useLoad({ key: ["own", "object"], load: () => Promise.reject({ message: "An object" }) });
    const missing = useLoad({ key: ["own", "missing"], load: async () => undefined as unknown as string });
    useLoad({
      key: ["own", "slow"],
      load: (signal) => {
        signals.push(signal);
        return new Promise<string>(() => {});
      },
    });
    const later = useLoad({
      key: ["own", "later"],
      load: async () => {
        throw new Error("Too early");
      },
      when: false,
    });
    const change = useChange({
      send: (...given: [string]) => {
        sent.push(given);
        return Promise.reject();
      },
    });
    const run = async () => {
      later.refetch();
      results.push(await change.run("v2"));
    };
    return (
      <>
        <p>
          {text.error?.message}, {nothing.error?.message}, {String(later.error)}
        </p>
        <p>
          {object.error?.message}, {missing.error?.message}
        </p>
        <p>{(own.data ?? 0) > 2 ? "Loaded often" : "Loaded once"}</p>
        <button type="button" onClick={run}>
          Run
        </button>
      </>
    );
  };
  open("/", [standard, { id: "own", slots: { "home.main": [Own] } }]);
  expect(await screen.findByRole("link", { name: "acme/web" })).toBeTruthy();
  expect(await screen.findByText("Loaded often")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  await waitFor(() =>
    expect(results).toMatchObject([{ ok: false, error: { message: "Something went wrong" } }]),
  );
  expect(sent).toEqual([["v2"]]);
  expect(screen.getByText("Just text, Something went wrong, null")).toBeTruthy();
  expect(screen.getByText("An object, The plugin loaded nothing")).toBeTruthy();
  expect(signals.map(({ aborted }) => aborted)).toEqual([false]);
  cleanup();
  expect(signals.map(({ aborted }) => aborted)).toEqual([true]);
});
