// @vitest-environment jsdom
import type { Deployment, Job, WorkflowForm } from "@github-custom-ui/sdk";
import standard from "@github-custom-ui/standard-pages";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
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
    { name: "note", description: null, required: false, field: { type: "string", default: null } },
    { name: "title", description: null, required: false, field: { type: "string", default: "None" } },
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
    "GET /repos/acme/web/environments": () => page(),
    "GET /github": () => Response.json({ data: [{ name: "main" }, { name: "fix/1" }], nextPath: null }),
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

test.each([
  ["without write access", { "GET /repos/acme/web": () => Response.json({ ...web, access: "triage" }) }],
  ["in an archived repo", { "GET /repos/acme/web": () => Response.json({ ...web, archived: true }) }],
  [
    "when the operator switched it off",
    {
      "GET /session": () =>
        Response.json({ ...signedIn, disabledActions: ["run.rerun", "workflow.disable"] }),
    },
  ],
] as [string, Backend][])("no button to change something %s", async (_, answers) => {
  openStandard("/repos/acme/web/runs/7", answers);
  await screen.findByText("Broken");
  // The link appears once it is known what the person may do.
  await screen.findByRole("link", { name: run.sha.slice(0, 7) });
  expect(screen.queryByRole("button", { name: /Re-run/ })).toBeNull();
  fireEvent.click(screen.getByRole("link", { name: "Workflows" }));
  fireEvent.click(await screen.findByRole("link", { name: "Deploy" }));
  await screen.findByRole("heading", { name: "Deploy" });
  expect(screen.queryByRole("button", { name: "Disable" })).toBeNull();
});

test("a workflow starts with what the person filled in, and leads to the new run", async () => {
  const { asked } = openStandard("/repos/acme/web/workflows/3", {
    "POST /repos/acme/web/workflows/3/dispatch": () => Response.json({ runId: 7 }),
    "GET /repos/acme/web/environments": () =>
      page({ name: "staging", repo, latestDeployment: null, url: web.url }),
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
  // `note` and `target` have no default and were left empty. `title` was cleared on purpose.
  expect(await asked("POST /repos/acme/web/workflows/3/dispatch")[0]?.json()).toEqual({
    ref: "main",
    inputs: { version: "v2", title: "", copies: 3, region: "eu", dry_run: false },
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
      new URL(url).searchParams.has("cursor")
        ? page(deployJob)
        : Response.json({ items: [job], nextCursor: "next" }),
  });
  expect(await screen.findByRole("button", { name: /^deploy/ })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Show more" })).toBeNull();
});
