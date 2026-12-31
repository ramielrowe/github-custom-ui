// @vitest-environment jsdom
import { type Deployment, definePlugin, type Job, Link, type WorkflowForm } from "@github-custom-ui/sdk";
import type { Approval } from "@github-custom-ui/sdk/preview";
import standard from "@github-custom-ui/standard-pages";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";
import { alice, type Backend, failure, open, page, run, signedIn, web } from "./open.tsx";

const repo = { owner: "acme", name: "web" };
const job: Job = {
  id: 71,
  repo,
  runId: 7,
  attempt: 1,
  name: "test",
  state: "completed",
  conclusion: "success",
  startedAt: "2026-12-30T12:00:00Z",
  completedAt: "2026-12-30T12:01:05Z",
  runnerName: "runner-1",
  steps: [
    {
      number: 1,
      name: "Run npm test",
      state: "completed",
      conclusion: "success",
      startedAt: "2026-12-30T12:00:00Z",
      completedAt: "2026-12-30T12:00:12Z",
    },
  ],
  url: "https://github.com/acme/web/actions/runs/7/job/71",
};
const deployJob: Job = { ...job, id: 72, name: "deploy", conclusion: "failure", steps: [] };
const workflow = {
  id: 3,
  repo,
  name: "Deploy",
  path: ".github/workflows/deploy.yml",
  enabled: true,
  url: "https://github.com/acme/web/actions/workflows/deploy.yml",
};
const deployment: Deployment = {
  id: 5,
  repo,
  environment: "production",
  ref: "main",
  sha: run.sha,
  description: null,
  task: "deploy",
  payload: null,
  state: "success",
  createdBy: alice,
  createdAt: "2026-12-30T12:00:00Z",
  updatedAt: "2026-12-30T12:01:00Z",
  runId: 7,
  environmentUrl: "https://web.example.com/",
};
const form: WorkflowForm = {
  ref: "main",
  canStart: { allowed: true, reason: null },
  inputs: [
    {
      name: "version",
      description: "What to deploy",
      required: true,
      field: { type: "string", default: "latest" },
    },
    { name: "parts", description: null, required: false, field: { type: "number", default: 4 } },
    { name: "note", description: null, required: false, field: { type: "string", default: null } },
    { name: "title", description: null, required: false, field: { type: "string", default: "None" } },
    {
      name: "size",
      description: null,
      required: false,
      field: { type: "number", default: 12345678901234567000 },
    },
    { name: "copies", description: null, required: false, field: { type: "number", default: 2 } },
    {
      name: "region",
      description: null,
      required: true,
      field: { type: "choice", options: ["us", "eu"], default: null },
    },
    { name: "dry_run", description: null, required: false, field: { type: "boolean", default: true } },
    { name: "target", description: null, required: false, field: { type: "environment", default: null } },
  ],
};

const log = (text: string) => () => Response.json({ status: "available", text, truncated: false });
const done = () => new Response(null, { status: 204 });

/** What the start form reads from GitHub. */
function onGitHub({ url }: { url: string }) {
  const [path] = (new URL(url).searchParams.get("path") ?? "").split("?");
  if (path === "/repos/acme/web/environments") {
    return Response.json({ data: { environments: [{ name: "staging" }] }, nextPath: null });
  }
  if (path !== "/repos/acme/web/branches") throw new Error(`Unexpected ${path}`);
  return Response.json({ data: [{ name: "main" }, { name: "fix/1" }], nextPath: null });
}

const openStandard = (address: string, answers: Backend = {}) =>
  open(address, [standard], {
    "GET /repos/acme/web": () => Response.json(web),
    "GET /repos/acme/web/runs/7": () => Response.json(run),
    "GET /repos/acme/web/runs/7/jobs": () => page(job, deployJob),
    "GET /repos/acme/web/runs/7/artifacts": () => page(),
    "GET /repos/acme/web/jobs/71/log": log("All good"),
    "GET /repos/acme/web/jobs/72/log": log("Broken"),
    "GET /repos/acme/web/workflows": () => page(workflow),
    "GET /repos/acme/web/workflows/3/form": () => Response.json(form),
    "GET /github": onGitHub,
    ...answers,
  });

const query = (request: Request | undefined) => new URL(request?.url ?? "").searchParams;
const button = (name: string) => screen.findByRole("button", { name });
const click = async (name: string) => fireEvent.click(await button(name));

afterEach(() => void vi.useRealTimers());

test("repos are found by name", async () => {
  const { asked } = openStandard("/");
  const field = await screen.findByRole("searchbox", { name: "Find a repo" });
  fireEvent.change(field, { target: { value: " we " } });
  expect(asked("GET /repos")).toHaveLength(1);
  fireEvent.keyDown(field, { key: "Enter" });
  await waitFor(() => expect(asked("GET /repos")).toHaveLength(2));
  expect(query(asked("GET /repos")[1]).get("search")).toBe("we");
  expect(window.location.search).toBe("?search=we");
});

test("runs are found with filters, which stay in the address", async () => {
  const { asked } = openStandard("/repos/acme/web/runs?status=failure", {
    "GET /repos/acme/web/runs": ({ url }) => (new URL(url).searchParams.has("branch") ? page() : page(run)),
  });
  const link = await screen.findByRole("link", { name: "Deploy" });
  expect(link.getAttribute("href")).toBe("/repos/acme/web/runs/7");
  await screen.findByRole("option", { name: "Deploy" });
  fireEvent.change(screen.getByLabelText("Workflow"), { target: { value: "3" } });
  const branch = screen.getByLabelText("Branch");
  fireEvent.change(branch, { target: { value: "gone" } });
  fireEvent.blur(branch);
  expect(await screen.findByText("No runs fit these filters.")).toBeTruthy();
  expect(window.location.search).toBe("?status=failure&workflow=3&branch=gone");
  const last = query(asked("GET /repos/acme/web/runs").at(-1));
  expect(Object.fromEntries(last)).toEqual({ status: "failure", workflowId: "3", branch: "gone" });

  await click("Clear filters");
  await waitFor(() => expect(window.location.search).toBe(""));
  expect((branch as HTMLInputElement).value).toBe("");
});

test("a run shows its failed job first, and any other on request", async () => {
  const { asked } = openStandard("/repos/acme/web/runs/7");
  expect(await screen.findByText("Broken")).toBeTruthy();
  expect(asked("GET /repos/acme/web/jobs/71/log")).toHaveLength(0);
  fireEvent.click(await screen.findByRole("button", { name: /^test/ }));
  expect(await screen.findByText("All good")).toBeTruthy();
  expect(screen.getByText("Run npm test")).toBeTruthy();
  expect(screen.getByText("12s")).toBeTruthy();
  expect(window.location.search).toBe("?job=71");
});

test("a running job links to its log on GitHub, and does not ask for it", async () => {
  const running: Job = { ...job, state: "running", conclusion: null, completedAt: null };
  const { asked } = openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7": () =>
      Response.json({ ...run, state: "running", conclusion: null, completedAt: null }),
    "GET /repos/acme/web/runs/7/jobs": () => page(running),
  });
  const link = await screen.findByRole("link", { name: "follow it on GitHub" });
  expect(link.getAttribute("href")).toBe(job.url);
  expect(await button("Cancel run")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Re-run all jobs" })).toBeNull();
  expect(asked("GET /repos/acme/web/jobs/71/log")).toHaveLength(0);
});

test("a log that GitHub is still saving appears by itself", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let saved = false;
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/jobs/72/log": () =>
      saved ? log("Here it is")() : Response.json({ status: "not_finished" }),
  });
  await screen.findByText("GitHub is still saving the log…");
  saved = true;
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(await screen.findByText("Here it is")).toBeTruthy();
});

test("a re-run asks first, and then the page moves to the new attempt", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let attempt = 1;
  const { asked } = openStandard("/repos/acme/web/runs/7?job=71", {
    "GET /repos/acme/web/runs/7": () =>
      Response.json(attempt === 1 ? run : { ...run, attempt, state: "queued", conclusion: null }),
    "GET /repos/acme/web/runs/7/jobs": ({ url }) =>
      new URL(url).searchParams.get("attempt") === "2"
        ? page({ ...job, id: 81, attempt: 2, name: "test again", state: "queued", conclusion: null })
        : page(job, deployJob),
    "POST /repos/acme/web/runs/7/rerun": done,
  });
  await click("Re-run failed jobs");
  expect(asked("POST /repos/acme/web/runs/7/rerun")).toHaveLength(0);
  await click("No");
  expect(document.activeElement?.textContent).toBe("Re-run failed jobs");
  await click("Re-run failed jobs");
  await click("Yes, re-run failed jobs");

  // GitHub does not show the new attempt at once.
  expect(await screen.findByText("The next attempt is starting…")).toBeTruthy();
  expect(await asked("POST /repos/acme/web/runs/7/rerun")[0]?.json()).toEqual({ jobs: "failed" });
  expect(screen.queryByRole("button", { name: "Re-run all jobs" })).toBeNull();
  expect(window.location.search).toBe("");
  attempt = 2;
  await act(() => vi.advanceTimersByTimeAsync(3000));
  expect(await screen.findByRole("heading", { name: "test again" })).toBeTruthy();
  expect(screen.queryByText("The next attempt is starting…")).toBeNull();
});

test("one job can run again, and a refusal says why", async () => {
  const { asked } = openStandard("/repos/acme/web/runs/7", {
    "POST /repos/acme/web/runs/7/rerun": () => failure("conflict", 409),
  });
  await click("Re-run this job");
  await click("Yes, re-run this job");
  expect((await screen.findByRole("alert")).textContent).toBe("Because of conflict");
  expect(await asked("POST /repos/acme/web/runs/7/rerun")[0]?.json()).toEqual({ jobs: "one", jobId: 72 });
  expect(await button("Re-run this job")).toBeTruthy();
});

test("an earlier attempt can be looked at, but not run again", async () => {
  const { asked } = openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7": ({ url }) =>
      Response.json({ ...run, attempt: Number(new URL(url).searchParams.get("attempt") ?? 2) }),
  });
  await button("Re-run all jobs");
  fireEvent.change(screen.getByLabelText("Attempt"), { target: { value: "1" } });
  await waitFor(() =>
    expect(query(asked("GET /repos/acme/web/runs/7/jobs").at(-1)).get("attempt")).toBe("1"),
  );
  await waitFor(() => expect(screen.queryByRole("button", { name: "Re-run all jobs" })).toBeNull());
  expect(window.location.search).toBe("?attempt=1");
});

test("a run that ignores a cancel can be stopped by force", async () => {
  const { asked } = openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7": () =>
      Response.json({ ...run, state: "running", conclusion: null, completedAt: null }),
    "POST /repos/acme/web/runs/7/cancel": done,
  });
  await click("Cancel run");
  await click("Yes, cancel run");
  await click("Force cancel");
  await click("Yes, force cancel");
  await waitFor(() => expect(asked("POST /repos/acme/web/runs/7/cancel")).toHaveLength(2));
  const sent = asked("POST /repos/acme/web/runs/7/cancel").map((request) => request.json());
  expect(await Promise.all(sent)).toEqual([{ force: false }, { force: true }]);
});

describe.each([
  ["without write access", { "GET /repos/acme/web": () => Response.json({ ...web, access: "triage" }) }],
  ["in an archived repo", { "GET /repos/acme/web": () => Response.json({ ...web, archived: true }) }],
  [
    "when the operator switched it off",
    {
      "GET /session": () =>
        Response.json({
          ...signedIn,
          disabledActions: ["run.rerun", "run.cancel", "workflow.disable", "workflow.enable"],
        }),
    },
  ],
] as [string, Backend][])("no button to change something %s", (_, answers) => {
  test.each([
    ["ended", "enabled", run],
    ["running", "disabled", { ...run, state: "running", conclusion: null, completedAt: null }],
  ])("of a run that is %s and a workflow that is %s", async (_, state, run) => {
    openStandard("/repos/acme/web/runs/7", {
      "GET /repos/acme/web/runs/7": () => Response.json(run),
      "GET /repos/acme/web/workflows": () => page({ ...workflow, enabled: state === "enabled" }),
      ...answers,
    });
    await screen.findByRole("heading", { name: "Deploy" });
    // The link appears once it is known what the person may do.
    await screen.findByRole("link", { name: run.sha.slice(0, 7) });
    expect(screen.queryByRole("button", { name: /Re-run|Cancel/ })).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Workflows" }));
    fireEvent.click(await screen.findByRole("link", { name: "Deploy" }));
    await screen.findByRole("heading", { name: "Deploy" });
    expect(screen.queryByRole("button", { name: /Disable|Enable/ })).toBeNull();
  });
});

test("a workflow starts with what the person filled in, and leads to the new run", async () => {
  const { asked } = openStandard("/repos/acme/web/workflows/3", {
    "POST /repos/acme/web/workflows/3/dispatch": () => Response.json({ runId: 7 }),
  });
  const version = (await screen.findByLabelText("What to deploy (required)")) as HTMLInputElement;
  expect(version.value).toBe("latest");
  fireEvent.change(version, { target: { value: "v2" } });
  fireEvent.change(screen.getByLabelText("title"), { target: { value: "" } });
  fireEvent.change(screen.getByLabelText("copies"), { target: { value: "3" } });
  const region = screen.getByLabelText("region (required)") as HTMLSelectElement;
  // Nothing is chosen for the person.
  expect([region.value, region.checkValidity()]).toEqual(["", false]);
  fireEvent.change(region, { target: { value: "eu" } });
  fireEvent.click(screen.getByLabelText("dry_run"));
  await screen.findByRole("option", { name: "staging" });
  await click("Start on main");

  await waitFor(() => expect(window.location.pathname).toBe("/repos/acme/web/runs/7"));
  // `size` keeps its default. `note` and `target` have no default and were left empty. `title` was cleared on purpose.
  expect(await asked("POST /repos/acme/web/workflows/3/dispatch")[0]?.json()).toEqual({
    ref: "main",
    inputs: { version: "v2", parts: "4", title: "", copies: "3", region: "eu", dry_run: false },
  });
});

test("the form follows the chosen branch, and says why someone cannot start it", async () => {
  openStandard("/repos/acme/web/workflows/3", {
    "GET /repos/acme/web/workflows/3/form": ({ url }) => {
      const ref = new URL(url).searchParams.get("ref");
      if (ref === null) return Response.json(form);
      const canStart = { allowed: false, reason: `${ref} does not have this workflow` };
      return Response.json({ ref, inputs: [], canStart });
    },
  });
  await button("Start on main");
  await screen.findByRole("option", { name: "fix/1" });
  fireEvent.change(screen.getByLabelText("Branch or tag"), { target: { value: "fix/1" } });
  expect(await screen.findByText("fix/1 does not have this workflow.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Start/ })).toBeNull();

  // Another name can be typed, such as a tag.
  fireEvent.change(screen.getByLabelText("Branch or tag"), { target: { value: "\n" } });
  const typed = await screen.findByRole("searchbox", { name: "Branch or tag" });
  fireEvent.change(typed, { target: { value: "v1" } });
  fireEvent.keyDown(typed, { key: "Enter" });
  expect(await screen.findByText("v1 does not have this workflow.")).toBeTruthy();
});

test("a workflow can be disabled and enabled", async () => {
  let enabled = true;
  openStandard("/repos/acme/web/workflows/3", {
    "GET /repos/acme/web/workflows": () => page({ ...workflow, enabled }),
    "POST /repos/acme/web/workflows/3/disable": () => {
      enabled = false;
      return done();
    },
    "POST /repos/acme/web/workflows/3/enable": () => {
      enabled = true;
      return done();
    },
  });
  await click("Disable");
  await click("Yes, disable");
  await click("Enable");
  expect(await button("Disable")).toBeTruthy();
});

test("an environment leads to its deployments, and they lead to their run and site", async () => {
  const { asked } = openStandard("/repos/acme/web/environments", {
    "GET /repos/acme/web/environments": () =>
      page(
        { name: "production", repo, latestDeployment: deployment, url: web.url },
        { name: "staging", repo, latestDeployment: null, url: web.url },
      ),
    "GET /repos/acme/web/deployments": () => page(deployment),
  });
  expect(await screen.findByText("Nothing was deployed here yet.")).toBeTruthy();
  fireEvent.click(screen.getAllByRole("link", { name: "History" })[0] as HTMLElement);
  const row = within((await screen.findByRole("cell", { name: "production" })).closest("tr") as HTMLElement);
  expect(query(asked("GET /repos/acme/web/deployments")[0]).get("environment")).toBe("production");
  expect(row.getByText("Succeeded")).toBeTruthy();
  expect(row.getByRole("link", { name: "Run" }).getAttribute("href")).toBe("/repos/acme/web/runs/7");
  expect(row.getByRole("link", { name: "Site" }).getAttribute("href")).toBe("https://web.example.com/");
});

test("every job of a large run is there", async () => {
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7/jobs": ({ url }) =>
      ({
        null: Response.json({ items: [job], nextCursor: "2" }),
        2: Response.json({ items: [{ ...job, id: 73, name: "lint" }], nextCursor: "3" }),
        3: page(deployJob),
      })[String(new URL(url).searchParams.get("cursor"))] ?? failure("invalid_request", 400),
  });
  expect(await screen.findByRole("button", { name: /^deploy/ })).toBeTruthy();
  // The failed one comes last, and is still the one to show.
  expect(await screen.findByRole("heading", { name: "deploy" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Show more" })).toBeNull();
});

test("the start button waits for the environments, and lines of a default stay apart", async () => {
  let answer = (_: Response) => {};
  const { asked } = openStandard("/repos/acme/web/workflows/3", {
    "GET /repos/acme/web/workflows/3/form": () =>
      Response.json({
        ...form,
        inputs: [
          {
            name: "target",
            description: null,
            required: false,
            field: { type: "environment", default: "staging" },
          },
          { name: "notes", description: null, required: false, field: { type: "string", default: "a\nb" } },
        ],
      }),
    "GET /github": (request) =>
      request.url.includes("branches")
        ? onGitHub(request)
        : new Promise<Response>((resolve) => {
            answer = resolve;
          }),
    "POST /repos/acme/web/workflows/3/dispatch": () => Response.json({ runId: 7 }),
  });
  const start = (await button("Start on main")) as HTMLButtonElement;
  expect(start.form?.checkValidity()).toBe(false);
  await waitFor(() => expect(asked("GET /github")).toHaveLength(2));
  answer(
    Response.json({ data: { environments: [{ name: "production" }, { name: "staging" }] }, nextPath: null }),
  );
  await screen.findByRole("option", { name: "production" });
  expect(start.form?.checkValidity()).toBe(true);
  fireEvent.click(start);
  await waitFor(() => expect(window.location.pathname).toBe("/repos/acme/web/runs/7"));
  const sent = await asked("POST /repos/acme/web/workflows/3/dispatch")[0]?.json();
  expect(sent.inputs).toEqual({ target: "staging", notes: "a\nb" });
});

test("steps of a running job move on, and the page stays with the job that it shows", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const running: Job = { ...job, state: "running", conclusion: null, completedAt: null };
  const step = (name: string) => ({ ...job.steps[0], name });
  let ended = false;
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7": () =>
      Response.json({ ...run, state: "running", conclusion: null, completedAt: null }),
    "GET /repos/acme/web/runs/7/jobs": () =>
      ended
        ? page({ ...job, steps: [step("Last step")] }, { ...running, id: 72, name: "deploy" })
        : page({ ...running, steps: [step("First step")] }, { ...job, id: 72, name: "deploy" }),
  });
  await screen.findByText("First step");
  ended = true;
  await act(() => vi.advanceTimersByTimeAsync(10_000));
  expect(await screen.findByText("Last step")).toBeTruthy();
  expect(screen.getByRole("heading", { name: "test" })).toBeTruthy();
});

test("without the latest attempt, an earlier one offers no re-run, and the page says why", async () => {
  openStandard("/repos/acme/web/runs/7?attempt=1", {
    "GET /repos/acme/web/runs/7": ({ url }) =>
      new URL(url).searchParams.has("attempt") ? Response.json(run) : failure("forbidden", 403),
  });
  await screen.findByText("Broken");
  await screen.findByRole("link", { name: run.sha.slice(0, 7) });
  expect(screen.getByRole("alert").textContent).toContain("Because of forbidden");
  expect(screen.queryByRole("button", { name: /Re-run/ })).toBeNull();
});

test("artifacts can be downloaded until they expire", async () => {
  const artifact = {
    id: 9,
    name: "report",
    sizeBytes: 48_200,
    createdAt: null,
    expiresAt: null,
    expired: false,
  };
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/runs/7/artifacts": () =>
      page(
        { ...artifact, url: "https://github.com/acme/web/actions/runs/7/artifacts/9" },
        { ...artifact, id: 10, name: "old", expired: true, url: web.url },
        { ...artifact, id: 11, name: "large", sizeBytes: 2_500_000_000, url: web.url },
      ),
  });
  const link = await screen.findByRole("link", { name: "report" });
  expect(link.getAttribute("href")).toBe("https://github.com/acme/web/actions/runs/7/artifacts/9");
  expect(screen.getByText("48 kB")).toBeTruthy();
  expect(screen.getByText("2.5 GB")).toBeTruthy();
  expect(screen.getByText("old (expired)")).toBeTruthy();
  expect(screen.queryByRole("link", { name: "old" })).toBeNull();
});

test.each([
  ["never_ran", "This job did not run, so it has no log."],
  ["expired", "GitHub no longer has this log."],
])("a log that is %s says so", async (status, message) => {
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/jobs/72/log": () => Response.json({ status }),
  });
  expect(await screen.findByText(message)).toBeTruthy();
});

test("a log opens the group with an error, and can show times", async () => {
  const at = "2026-12-30T12:00:00.0000000Z";
  const text = [
    `${at} ##[group]Quiet`,
    "hidden",
    "##[endgroup]",
    "##[group]Loud",
    "##[error]Boom",
    "##[endgroup]",
    `${at} The end`,
  ].join("\n");
  openStandard("/repos/acme/web/runs/7", {
    "GET /repos/acme/web/jobs/72/log": () => Response.json({ status: "available", text, truncated: true }),
  });
  expect(await screen.findByText("Boom")).toBeTruthy();
  expect(screen.queryByText("hidden")).toBeNull();
  expect(screen.getByText("This log is long, so you see only its end.")).toBeTruthy();
  fireEvent.click(screen.getByLabelText("Show times"));
  expect(await screen.findByText(/^2026-12-30 12:00:00\s+The end$/)).toBeTruthy();
});

test("a rate limit says when to try again", async () => {
  const retryAt = "2026-12-30T13:00:00Z";
  openStandard("/", {
    "GET /repos": () =>
      Response.json(
        { error: { code: "rate_limited", message: "Too many requests.", retryAt } },
        { status: 429 },
      ),
  });
  const time = new Date(retryAt).toLocaleTimeString();
  expect((await screen.findByRole("alert")).textContent).toContain(`Try again after ${time}.`);
});

test("plugins fill the slots of the standard pages, and get what the page shows", async () => {
  const plugin = definePlugin({
    id: "own",
    pages: [],
    slots: {
      "repo.tabs": [({ repo }) => <Link to="/">Tab {JSON.stringify(repo)}</Link>],
      "run.actions": [({ run }) => <p>Action {run.attempt}</p>],
      "run.main": [({ run }) => <p>Main {run.attempt}</p>],
      "environment.main": [({ environment }) => <p>In {environment.name}</p>],
    },
  });
  open("/repos/acme/web/runs/7?attempt=1", [standard, plugin], {
    "GET /repos/acme/web": () => Response.json(web),
    "GET /repos/acme/web/runs/7": ({ url }) =>
      Response.json({ ...run, attempt: Number(new URL(url).searchParams.get("attempt") ?? 2) }),
    "GET /repos/acme/web/runs/7/jobs": () => page(),
    "GET /repos/acme/web/runs/7/artifacts": () => page(),
    "GET /repos/acme/web/environments": () =>
      page({ name: "staging", repo, latestDeployment: null, url: web.url }),
  });
  expect(await screen.findByText("Action 1")).toBeTruthy();
  expect(screen.getByText("Main 1")).toBeTruthy();
  expect(screen.getByRole("link", { name: `Tab ${JSON.stringify(repo)}` })).toBeTruthy();
  fireEvent.click(screen.getByRole("link", { name: "Environments" }));
  expect(await screen.findByText("In staging")).toBeTruthy();
});

test.each([
  ["page.runs", "/repos/acme/web/runs"],
  ["page.run", "/repos/acme/web/runs/7"],
  ["page.workflows", "/repos/acme/web/workflows"],
  ["page.workflow", "/repos/acme/web/workflows/3"],
  ["page.environments", "/repos/acme/web/environments"],
  ["page.deployments", "/repos/acme/web/deployments"],
] as const)("a plugin can replace %s", async (name, address) => {
  open(address, [standard, definePlugin({ id: "own", replace: { [name]: () => <p>My {name}</p> } })]);
  expect(await screen.findByText(`My ${name}`)).toBeTruthy();
});

describe("approvals", () => {
  const yes = { allowed: true, reason: null };
  const no = (reason: string) => ({ allowed: false, reason });
  const approval: Approval = {
    id: "9",
    repo,
    environment: "production",
    style: "app_run",
    sha: run.sha,
    state: "requested",
    outcome: null,
    warning: null,
    deployedSha: "f".repeat(40),
    comment: "Fixes the login",
    requestedBy: { ...alice, login: "bob" },
    requestedAt: "2026-12-30T12:00:00Z",
    updatedAt: "2026-12-30T12:00:00Z",
    decisions: [],
    run: null,
    pullRequest: null,
    canApprove: yes,
    canReject: yes,
    canCancel: no("Only the person who asked can withdraw this"),
  };
  const policy = {
    style: "app_run",
    approverTeams: ["leads", "release-approvers"],
    allowSelfApproval: false,
    canRequest: yes,
    canChooseCommit: true,
    warnings: [] as string[],
  };
  const environments = (approval: object | null) => () =>
    page({ name: "production", repo, latestDeployment: null, url: web.url, approval });
  const body = async (request: Request | undefined) => request?.json();

  test("a request is found and approved with a comment", async () => {
    let current = approval;
    const { asked } = openStandard("/approvals?mine=true&state=requested&repo=web", {
      "GET /approvals": () => page(current),
      "GET /approvals/9": () => Response.json(current),
      "GET /github": () => Response.json({ data: { status: "ahead" }, nextPath: null }),
      "POST /approvals/9/approve": () => {
        current = {
          ...approval,
          state: "deploying",
          canApprove: no("This request is not waiting any more"),
          canReject: no("This request is not waiting any more"),
          run: { id: 7, url: run.url },
          decisions: [{ verdict: "approved", by: alice, at: "2026-12-30T12:05:00Z", comment: "Go" }],
        };
        return Response.json(current);
      },
    });
    fireEvent.click(await screen.findByRole("link", { name: "web to production" }));
    const search = query(asked("GET /approvals")[0]);
    expect([...search]).toEqual(
      expect.arrayContaining([
        ["canApprove", "true"],
        ["state", "requested"],
        ["repo", "acme/web"],
      ]),
    );
    const compare = await screen.findByRole("link", {
      name: "What is new since the last approved deployment",
    });
    expect(compare.getAttribute("href")).toBe(`${web.url}/compare/${"f".repeat(40)}...${run.sha}`);
    fireEvent.change(screen.getByLabelText("Comment (optional)"), { target: { value: " Go " } });
    await click("Approve");
    expect(screen.getByText("Deploy 0123456 to production now?")).toBeTruthy();
    expect(asked("POST /approvals/9/approve")).toHaveLength(0);
    await click("Yes, approve");
    expect(await screen.findByText("Deploying")).toBeTruthy();
    expect(await body(asked("POST /approvals/9/approve")[0])).toEqual({ sha: run.sha, comment: "Go" });
    expect(screen.getByRole("link", { name: "Run" }).getAttribute("href")).toBe("/repos/acme/web/runs/7");
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull();
    expect(screen.queryByText(/not waiting any more/)).toBeNull();
  });

  test("a person who cannot approve hears why, and can withdraw their own request", async () => {
    const own = "You cannot approve your own request for this environment";
    const { asked } = openStandard("/approvals/9", {
      "GET /approvals/9": () =>
        Response.json({ ...approval, canApprove: no(own), canReject: no(own), canCancel: yes }),
      "POST /approvals/9/cancel": () => failure("conflict", 409),
    });
    expect(await screen.findByText(`${own}.`)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Approve" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Reject" })).toBeNull();
    await click("Withdraw");
    await click("Yes, withdraw");
    expect((await screen.findByRole("alert")).textContent).toContain("Because of conflict");
    // Someone else may have been faster, so the page looks again.
    await waitFor(() => expect(asked("GET /approvals/9")).toHaveLength(2));
  });

  test("a request that goes back to an earlier commit says so", async () => {
    openStandard("/approvals/9", {
      "GET /approvals/9": () => Response.json(approval),
      "GET /github": () => Response.json({ data: { status: "behind" }, nextPath: null }),
    });
    expect(await screen.findByText("This goes back to an earlier commit.")).toBeTruthy();
    const link = screen.getByRole("link", { name: "What this takes back" });
    expect(link.getAttribute("href")).toBe(`${web.url}/compare/${run.sha}...${"f".repeat(40)}`);
  });

  test("a comparison that failed does not look like good news", async () => {
    openStandard("/approvals/9", {
      "GET /approvals/9": () => Response.json(approval),
      "GET /github": () => failure("not_found", 404),
    });
    expect(await screen.findByText(/GitHub did not compare this commit/)).toBeTruthy();
  });

  test("shows an earlier commit also without the link to GitHub", async () => {
    openStandard("/approvals/9", {
      "GET /approvals/9": () => Response.json(approval),
      "GET /repos/acme/web": () => failure("not_found", 404),
      "GET /github": () => Response.json({ data: { status: "behind" }, nextPath: null }),
    });
    expect(await screen.findByText("This goes back to an earlier commit.")).toBeTruthy();
  });

  test("half the name of a repo finds nothing", async () => {
    const { asked } = openStandard("/approvals?repo=acme/", { "GET /approvals": () => page(approval) });
    expect(await screen.findByText("No approvals fit these filters.")).toBeTruthy();
    expect(asked("GET /approvals")).toHaveLength(0);
  });

  test("a deployment that never checked its approval stands out", async () => {
    const warning = "This deployment never checked its approval, so it would have run without one";
    openStandard("/approvals/9", {
      "GET /approvals/9": () => Response.json({ ...approval, state: "done", outcome: "success", warning }),
    });
    expect((await screen.findByRole("alert")).textContent).toBe(`${warning}.`);
    expect(screen.getByText("Deployed")).toBeTruthy();
  });

  test("someone asks for a deployment on the page of the environments", async () => {
    const { asked } = openStandard("/repos/acme/web/environments", {
      "GET /repos/acme/web/environments": environments({
        ...policy,
        warnings: ["Every branch can deploy here"],
      }),
      "POST /repos/acme/web/approvals": () => Response.json(approval),
      "GET /approvals/9": () => Response.json(approval),
    });
    expect(
      await screen.findByText(/Deployments need an approval from leads or release-approvers/),
    ).toBeTruthy();
    expect(screen.getByText("Warning: Every branch can deploy here.")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Comment (optional)"), { target: { value: "Fixes the login" } });
    await click("Ask for approval");
    expect(await screen.findByRole("heading", { name: "web to production" })).toBeTruthy();
    expect(await body(asked("POST /repos/acme/web/approvals")[0])).toEqual({
      environment: "production",
      sha: null,
      comment: "Fixes the login",
    });
  });

  test("an environment says why nobody can ask", async () => {
    openStandard("/repos/acme/web/environments", {
      "GET /repos/acme/web/environments": environments({
        ...policy,
        approverTeams: [],
        canRequest: no("The file .github/approvals.yml has a mistake"),
      }),
    });
    expect(await screen.findByText("The file .github/approvals.yml has a mistake.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Ask for approval" })).toBeNull();
  });
});
