// @vitest-environment jsdom
import releaseBoard from "@github-custom-ui/example-release-board";
import { definePage, definePlugin, useLiveData } from "@github-custom-ui/sdk";
import standardPages from "@github-custom-ui/standard-pages";
import { screen, waitFor } from "@testing-library/react";
import { expect, test } from "vitest";
import { type Backend, failure, open, page, run, web } from "./open.tsx";

const DATA = "GET /repos/acme/web/runs/7/live-data";
const RUNS = "GET /repos/acme/web/runs";
const updatedAt = "2026-12-30T12:00:00Z";
const items = (...values: unknown[]) =>
  Response.json({
    items: values.map((value, index) => ({ jobId: index + 1, name: "tests", value, updatedAt })),
  });

function Passed() {
  const { data, error } = useLiveData(run, {
    name: "tests",
    parse: (value) => {
      const { passed } = value as { passed?: number };
      if (passed === undefined) throw new Error("Nothing passed");
      return passed;
    },
  });
  return <output>{`${data?.map(({ jobId, value }) => `${jobId}:${value}`)} ${error?.message}`}</output>;
}

/** Opens a page with the component. Gives what `open` gives, and a function that sends a signal. */
function openWith(answers: Backend) {
  const pages = [definePage({ path: "/", title: "Test", component: Passed })];
  let send = (_signal: object) => {};
  const signals = () =>
    new Response(
      new ReadableStream({
        start(stream) {
          send = (signal) => stream.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(signal)}\n\n`));
        },
      }),
    );
  const app = open("/", [definePlugin({ id: "test", pages })], { "GET /signals": signals, ...answers });
  return { ...app, send: (signal: object) => send(signal) };
}

const shows = (text: string) => waitFor(() => expect(screen.getByRole("status").textContent).toBe(text));

test("a plugin gets the values of each job, and new ones by itself", async () => {
  let values: unknown[] = [];
  const { asked, send } = openWith({ [DATA]: () => items(...values) });
  await shows(" undefined");
  const query = new URL(asked(DATA)[0]?.url ?? "").searchParams;
  expect([query.get("attempt"), query.get("name")]).toEqual(["1", "tests"]);

  values = [{ passed: 1 }, { passed: 0 }];
  // Names of repos can differ in case, and another run is of no interest.
  send({ type: "live_data", repo: { owner: "acme", name: "web" }, runId: 8 });
  send({ type: "live_data", repo: { owner: "Acme", name: "web" }, runId: 7 });
  await shows("1:1,2:0 undefined");
  const before = asked(DATA).length;
  for (let count = 0; count < 5; count++) {
    send({ type: "live_data", repo: { owner: "acme", name: "web" }, runId: 7 });
  }
  values = [{ passed: 2 }, { passed: 5 }];
  await shows("1:2,2:5 undefined");
  await new Promise((resolve) => setTimeout(resolve, 700));
  expect(asked(DATA).length - before).toBeLessThanOrEqual(2);
  // It says nothing about the runs themselves.
  expect(asked(RUNS)).toHaveLength(0);
});

test("a bad value does not hide the others", async () => {
  openWith({ [DATA]: () => items({ passed: 1 }, { other: 1 }, { passed: 3 }) });
  await shows("1:1,3:3 Nothing passed");
});

test("a page can show that the data did not arrive", async () => {
  openWith({ [DATA]: () => failure("forbidden", 403) });
  await shows("undefined Because of forbidden");
});

test("the sample plugin adds up the tests of all jobs until there is an artifact", async () => {
  open("/repos/acme/web/runs/7", [standardPages, releaseBoard], {
    "GET /repos/acme/web": () => Response.json(web),
    "GET /repos/acme/web/runs/7": () => Response.json({ ...run, state: "running", conclusion: null }),
    "GET /repos/acme/web/runs/7/jobs": () => page(),
    "GET /repos/acme/web/runs/7/artifacts": () => page(),
    [DATA]: () => items({ passed: 20, failed: 0 }, { passed: 5, failed: 1 }),
  });
  expect(await screen.findByText("So far: 25 passed, 1 failed")).toBeTruthy();
});
