// @vitest-environment jsdom
import { definePage, definePlugin, useLoad, useRepos, useRun, useRuns } from "@github-custom-ui/sdk";
import { createClient, createRegistry } from "@github-custom-ui/sdk/shell";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "../src/app.tsx";

const web = { owner: "acme", name: "web" };
const signedIn = {
  status: "signed_in",
  person: { id: 1, login: "alice", avatarUrl: "https://avatars.githubusercontent.com/u/1" },
  organization: "acme",
  disabledActions: [],
};

const plugin = definePlugin({
  id: "test",
  pages: [
    definePage({
      path: "/",
      title: "Test",
      component: () => {
        useRepos();
        const runs = useRuns(web);
        useRun(web, 7);
        useLoad({ key: ["test"], load: async () => ownLoads++ });
        useEffect(() => {
          if (autoLoad && runs.hasMore) runs.loadMore();
        });
        return (
          <>
            <output title={String(runs.data?.length)}>{runs.data?.[0]?.id}</output>
            <button type="button" onClick={runs.loadMore}>
              More
            </button>
          </>
        );
      },
    }),
  ],
});

let ownLoads = 0;
let asked: string[] = [];
/** The open streams, oldest first. */
let streams: { send: (text: string) => void; end: () => void; closed: boolean }[] = [];
let signalsAnswer: (() => Response) | undefined;
/** What the list of runs answers instead of nothing. */
let runsAnswer: ((request: Request) => Promise<Response>) | undefined;
/** The backend's data. A page shows a change once it has this number. */
let version = 0;
let autoLoad = true;

const later = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds));

const count = (path: string) => asked.filter((each) => each === path).length;
const RUN = `data: ${JSON.stringify({ type: "run", repo: web, runId: 7 })}\n\n`;

function openStream(signal: AbortSignal): Response {
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      const stream = {
        send: (text: string) => controller.enqueue(encoder.encode(text)),
        end: () => controller.close(),
        closed: false,
      };
      streams.push(stream);
      signal.addEventListener("abort", () => {
        stream.closed = true;
        controller.error(signal.reason);
      });
    },
  });
  return new Response(body, { headers: { "content-type": "text/event-stream" } });
}

function open() {
  const api = createClient(async (input) => {
    const request = input as Request;
    const path = new URL(request.url).pathname.replace("/api/v1", "");
    asked.push(path);
    if (path === "/signals") return signalsAnswer?.() ?? openStream(request.signal);
    if (path === "/session") return Response.json(signedIn);
    if (path.endsWith("/runs") && runsAnswer) return runsAnswer(request);
    if (path.endsWith("/7")) return Response.json({ id: 7 });
    return Response.json({ items: [], nextCursor: null });
  });
  return render(<App api={api} registry={createRegistry([plugin])} leaveFor={() => {}} />);
}

/** Lets time pass, and everything happen that was waiting for it. */
const pass = (milliseconds: number) => vi.advanceTimersByTimeAsync(milliseconds);

function setVisible(visible: boolean) {
  vi.spyOn(document, "visibilityState", "get").mockReturnValue(visible ? "visible" : "hidden");
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers();
  window.scrollTo = () => {};
  window.history.replaceState(null, "", "/");
  [ownLoads, asked, streams, version] = [0, [], [], 0];
  [signalsAnswer, runsAnswer, autoLoad] = [undefined, undefined, true];
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

test("a signal loads only what it is about, once for many signals", async () => {
  open();
  await pass(1_000);
  expect(streams).toHaveLength(1);
  const before = count("/repos/acme/web/runs");
  const repos = count("/repos");

  streams[0]?.send(": keep-alive\n\n");
  // One signal in two parts, and others that concern the same run.
  streams[0]?.send(RUN.slice(0, 20));
  streams[0]?.send(RUN.slice(20) + RUN);
  streams[0]?.send(`data: ${JSON.stringify({ type: "job", repo: web, runId: 7, jobId: 8 })}\n\n`);
  await pass(1_000);
  expect(count("/repos/acme/web/runs")).toBe(before + 1);
  expect(count("/repos/acme/web/runs/7")).toBe(before + 1);
  expect(count("/repos")).toBe(repos);

  // A busy repo does not use up the person's limit.
  for (let second = 0; second < 20; second++) {
    streams[0]?.send(RUN);
    await pass(1_000);
  }
  const more = count("/repos/acme/web/runs") - before - 1;
  expect(more).toBeGreaterThanOrEqual(2);
  expect(more).toBeLessThanOrEqual(4);
});

/** Answers with several parts, after some time each. */
const longList = (parts: number, milliseconds: number) => async (request: Request) => {
  const part = Number(new URL(request.url).searchParams.get("cursor") ?? 0);
  const now = version;
  await later(milliseconds);
  return Response.json({ items: [{ id: now }], nextCursor: part < parts - 1 ? String(part + 1) : null });
};

test.each([
  [10, 100],
  [10, 900],
  [3, 7_000],
])("a busy repo stays current with a list of %i parts that take %i ms each", async (parts, each) => {
  runsAnswer = longList(parts, each);
  const { container } = open();
  await pass(2 * parts * each + 1_000);
  const shown = () => Number(container.querySelector("output")?.textContent);
  const before = asked.length;
  for (let second = 0; second < 180; second++) {
    version += 1;
    streams[0]?.send(RUN);
    await pass(1_000);
  }
  expect(shown()).toBeGreaterThan(120);
  // Less than half of GitHub's 5,000 an hour.
  expect(asked.length - before).toBeLessThan(125);
});

test("loading more and an update do not cancel each other", async () => {
  runsAnswer = longList(2, 3_000);
  const { container } = open();
  // The first part is there, and the second is on its way.
  await pass(4_000);
  version = 5;
  streams[0]?.send(RUN);
  await pass(2_500);
  expect(asked.filter((path) => path.endsWith("/runs"))).toHaveLength(2);
  await pass(8_000);
  expect(container.querySelector("output")?.textContent).toBe("5");
  expect(container.querySelector("output")?.title).toBe("2");
});

test("asking for more during an update waits for it", async () => {
  autoLoad = false;
  runsAnswer = longList(2, 1_000);
  const { container } = open();
  await pass(15_000);
  version = 5;
  streams[0]?.send(RUN);
  await pass(1_000);
  fireEvent.click(screen.getByRole("button", { name: "More" }));
  fireEvent.click(screen.getByRole("button", { name: "More" }));
  await pass(5_000);
  expect(container.querySelector("output")?.textContent).toBe("5");
  expect(container.querySelector("output")?.title).toBe("2");
});

test("a change during the first load is not lost", async () => {
  runsAnswer = async () => {
    const now = version;
    await later(3_000);
    return Response.json({ items: [{ id: now }], nextCursor: null });
  };
  const { container } = open();
  await pass(1_000);
  version = 5;
  streams[0]?.send(RUN);
  await pass(8_000);
  expect(container.querySelector("output")?.textContent).toBe("5");
});

test("signals wait while GitHub's limit is used up", async () => {
  const retryAt = new Date(Date.now() + 600_000).toISOString();
  runsAnswer = async () =>
    Response.json({ error: { code: "rate_limited", message: "Later", retryAt } }, { status: 429 });
  const { container } = open();
  await pass(1_000);
  runsAnswer = async () => Response.json({ items: [{ id: 5 }], nextCursor: null });
  const before = asked.length;
  for (let i = 0; i < 50; i++) {
    streams[0]?.send(RUN);
    await pass(10_000);
  }
  expect(asked).toHaveLength(before);
  streams[0]?.send(RUN);
  await pass(40_000);
  streams[0]?.send(RUN);
  await pass(40_000);
  streams[0]?.send(RUN);
  await pass(25_000);
  expect(container.querySelector("output")?.textContent).toBe("5");
});

test("an event that makes no sense closes the connection before the next one", async () => {
  open();
  await pass(1_000);
  streams[0]?.send("data: {\n\n");
  await pass(3_000);
  expect(streams).toHaveLength(2);
  expect(streams[0]?.closed).toBe(true);
});

test("everything from GitHub loads again after an interruption, but not what plugins load", async () => {
  open();
  await pass(1_000);
  const before = count("/repos");
  streams[0]?.end();
  await pass(3_000);
  expect(streams).toHaveLength(2);
  expect(count("/repos")).toBe(before + 1);
  expect(count("/repos/acme/web/runs/7")).toBe(before + 1);

  streams[1]?.send('data: {"type":"refresh"}\n\n');
  await pass(1_000);
  expect(count("/repos")).toBe(before + 2);
  expect(ownLoads).toBe(1);
});

test("a silent connection is replaced, and signs of life keep it", async () => {
  open();
  await pass(1_000);
  for (let i = 0; i < 5; i++) {
    streams[0]?.send(":\n\n");
    await pass(30_000);
  }
  expect(streams).toHaveLength(1);
  await pass(20_000);
  expect(streams[0]?.closed).toBe(true);
  expect(streams).toHaveLength(2);
});

test("it tries less and less often while the backend is away", async () => {
  signalsAnswer = () => new Response(null, { status: 502 });
  open();
  await pass(60_000);
  const first = count("/signals");
  expect(first).toBeGreaterThanOrEqual(4);
  expect(first).toBeLessThanOrEqual(8);
  await pass(300_000);
  expect(count("/signals") - first).toBeLessThanOrEqual(20);
  signalsAnswer = undefined;
  await pass(31_000);
  expect(streams).toHaveLength(1);
});

test("connections that break at once do not load everything all the time", async () => {
  signalsAnswer = () => new Response(":\n\n");
  open();
  await pass(120_000);
  expect(count("/repos")).toBeLessThanOrEqual(10);
});

test("a hidden tab disconnects after a while, and comes back when the person does", async () => {
  open();
  await pass(1_000);
  setVisible(false);
  await pass(10_000);
  streams[0]?.send(":\n\n");
  setVisible(true);
  await pass(40_000);
  expect(streams).toHaveLength(1);
  streams[0]?.send(":\n\n");

  setVisible(false);
  await pass(16_000);
  expect(streams[0]?.closed).toBe(true);
  await pass(300_000);
  expect(streams).toHaveLength(1);
  setVisible(true);
  await pass(100);
  expect(streams).toHaveLength(2);
});

test("it checks who is signed in when the backend refuses, and stops with the page", async () => {
  signalsAnswer = () =>
    Response.json({ error: { code: "person_changed", message: "Changed", retryAt: null } }, { status: 409 });
  const { unmount } = open();
  await pass(500);
  expect(count("/session")).toBe(2);
  unmount();
  const before = asked.length;
  await pass(120_000);
  expect(asked).toHaveLength(before);
});
