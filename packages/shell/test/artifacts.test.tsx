// @vitest-environment jsdom
import releaseBoard from "@github-custom-ui/example-release-board";
import {
  definePage,
  definePlugin,
  useArtifactFile,
  useArtifactFiles,
  useRunData,
} from "@github-custom-ui/sdk";
import standardPages from "@github-custom-ui/standard-pages";
import { focusManager } from "@tanstack/react-query";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { expect, test } from "vitest";
import { type Backend, failure, open, page, run, web } from "./open.tsx";

const artifact = {
  id: 9,
  name: "results",
  sizeBytes: 100,
  createdAt: null,
  expiresAt: null,
  expired: false,
  url: "https://github.com/acme/web/actions/runs/7/artifacts/9",
};
const LIST = "GET /repos/acme/web/runs/7/artifacts";
const FILE = "GET /repos/acme/web/artifacts/9/file";

let parsed = 0;

function Data() {
  const [, setCount] = useState(0);
  const { data, error, isLoading, refetch } = useRunData(web, 7, {
    artifact: "results",
    file: "a b/summary.json",
    // Written inline on purpose, so it is another function each time.
    parse: (value) => {
      parsed += 1;
      const { passed } = value as { passed?: number };
      if (passed === undefined) throw new Error("Nothing passed");
      return passed as number;
    },
  });
  return (
    <>
      <output>{isLoading ? "loading" : error ? error.message : data === null ? "none" : data}</output>
      <button type="button" onClick={() => setCount((count) => count + 1)}>
        Draw
      </button>
      <button type="button" onClick={refetch}>
        Load
      </button>
    </>
  );
}

function openWith(component: () => React.ReactNode, answers: Backend) {
  parsed = 0;
  const plugin = definePlugin({ id: "test", pages: [definePage({ path: "/", title: "Test", component })] });
  return open("/", [plugin], answers);
}

const shows = (text: string) => waitFor(() => expect(screen.getByRole("status").textContent).toBe(text));
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

test("a plugin gets the JSON that a run uploaded, and loads it only once", async () => {
  const { asked } = openWith(Data, {
    [LIST]: () => page(artifact),
    [FILE]: () => new Response('{"passed":3}', { headers: { "content-type": "text/plain" } }),
  });
  await shows("3");
  expect(new URL(asked(LIST)[0]?.url ?? "").searchParams.get("name")).toBe("results");
  expect(new URL(asked(FILE)[0]?.url ?? "").searchParams.get("path")).toBe("a b/summary.json");
  const before = parsed;
  click("Draw");
  click("Load");
  await waitFor(() => expect(asked(LIST)).toHaveLength(2));
  await shows("3");
  expect(asked(FILE)).toHaveLength(1);
  expect(parsed).toBe(before);
});

test("a run without the artifact has no data, until it is uploaded", async () => {
  let items: unknown[] = [];
  const { asked } = openWith(Data, {
    [LIST]: () => page(...items),
    [FILE]: () => new Response('{"passed":4}'),
  });
  await shows("none");
  expect(asked(FILE)).toHaveLength(0);
  items = [artifact];
  click("Load");
  await shows("4");
  // Someone runs everything again, which deletes the artifact.
  items = [];
  click("Load");
  await shows("none");
});

test.each([
  ["Nothing passed", () => new Response("{}")],
  ["The file a b/summary.json is not valid JSON", () => new Response("passed: 3")],
  [
    "The file a b/summary.json is not valid JSON",
    () => new Response("", { headers: { "content-length": "0" } }),
  ],
  ["The plugin's `parse` returned nothing", () => new Response('{"passed":null}')],
  ["Because of too_large", () => failure("too_large", 413)],
])("a page can show what went wrong: %s", async (message, answer) => {
  openWith(Data, { [LIST]: () => page(artifact), [FILE]: answer });
  await shows(message);
});

test("a failed file loads again when asked", async () => {
  let works = false;
  openWith(Data, {
    [LIST]: () => page(artifact),
    [FILE]: () => (works ? new Response('{"passed":5}') : failure("forbidden", 403)),
  });
  await shows("Because of forbidden");
  works = true;
  click("Load");
  await shows("5");
});

test("the newest artifact counts, and expired ones do not", async () => {
  const old = { ...artifact, id: 12, createdAt: "2026-12-30T12:00:00Z" };
  const latest = { ...artifact, createdAt: "2026-12-30T12:05:00Z" };
  let items = [old, latest];
  const { asked } = openWith(Data, {
    [LIST]: () => page(...items),
    [FILE]: () => new Response('{"passed":6}'),
  });
  await shows("6");
  items = [{ ...latest, expired: true }];
  click("Load");
  await shows("none");
  expect(asked("GET /repos/acme/web/artifacts/12/file")).toHaveLength(0);
});

test("a file that can never be read is not asked for again and again", async () => {
  const { asked } = openWith(Data, { [LIST]: () => page(artifact), [FILE]: () => failure("too_large", 413) });
  await shows("Because of too_large");
  focusManager.setFocused(false);
  focusManager.setFocused(true);
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(asked(FILE)).toHaveLength(1);
});

test("each run and file has its own data", async () => {
  function Switch() {
    const [[runId, file], choose] = useState<[number, string]>([7, "a"]);
    const { data } = useRunData(web, runId, { artifact: "results", file, parse: String });
    return (
      <>
        <output>{data ?? "nothing"}</output>
        {[7, 8].flatMap((id) =>
          ["a", "b"].map((name) => (
            <button type="button" key={id + name} onClick={() => choose([id, name])}>
              {id + name}
            </button>
          )),
        )}
      </>
    );
  }
  const answer = (id: number) => (request: Request) =>
    Response.json(`${id} ${new URL(request.url).searchParams.get("path")}`);
  openWith(Switch, {
    [LIST]: () => page(artifact),
    "GET /repos/acme/web/runs/8/artifacts": () => page({ ...artifact, id: 10 }),
    [FILE]: answer(9),
    "GET /repos/acme/web/artifacts/10/file": answer(10),
  });
  await shows("9 a");
  for (const [name, text] of [
    ["7b", "9 b"],
    ["8b", "10 b"],
    ["8a", "10 a"],
    ["7a", "9 a"],
  ] as const) {
    click(name);
    await shows(text);
  }
});

test("data appears when a job ends, and a loaded file stays", async () => {
  let items: unknown[] = [];
  let send = (_signal: object) => {};
  const { asked } = openWith(Data, {
    "GET /signals": () =>
      new Response(
        new ReadableStream({
          start(stream) {
            send = (signal) =>
              stream.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(signal)}\n\n`));
          },
        }),
      ),
    [LIST]: () => page(...items),
    [FILE]: () => new Response('{"passed":7}'),
  });
  await shows("none");
  items = [artifact];
  send({ type: "job", repo: { owner: "acme", name: "web" }, runId: 7, jobId: 71 });
  await waitFor(() => expect(screen.getByRole("status").textContent).toBe("7"), { timeout: 5000 });
  const lists = asked(LIST).length;
  send({ type: "refresh" });
  await waitFor(() => expect(asked(LIST).length).toBeGreaterThan(lists), { timeout: 5000 });
  expect(asked(FILE)).toHaveLength(1);
}, 15_000);

test("text without an artifact is not asked for", async () => {
  function None() {
    const { data, isLoading } = useArtifactFile(web, undefined, "a");
    return <output>{`${data} ${isLoading}`}</output>;
  }
  const { asked } = openWith(None, {});
  await shows("undefined false");
  expect(asked(FILE)).toHaveLength(0);
});

test("a plugin can list an artifact and read text, also text that looks like JSON", async () => {
  function Files() {
    const list = useArtifactFiles(web, 9);
    const text = useArtifactFile(web, 9, "7.txt");
    return (
      <output>
        {list.data?.files.map((file) => file.path).join()} {typeof text.data} {text.data}
      </output>
    );
  }
  openWith(Files, {
    "GET /repos/acme/web/artifacts/9/files": () =>
      Response.json({ files: [{ path: "7.txt", sizeBytes: 3 }], truncated: false }),
    [FILE]: () => new Response("[7]"),
  });
  await shows("7.txt string [7]");
});

test("the sample plugin shows test results on the page of a run", async () => {
  open("/repos/acme/web/runs/7", [standardPages, releaseBoard], {
    "GET /repos/acme/web": () => Response.json(web),
    "GET /repos/acme/web/runs/7": () => Response.json(run),
    "GET /repos/acme/web/runs/7/jobs": () => page(),
    // The plugin asks for one name, and the page for all.
    [LIST]: ({ url }) => {
      const results = { ...artifact, name: "test-results" };
      const all = [{ ...artifact, id: 10, name: "coverage" }, results];
      return page(...(new URL(url).searchParams.has("name") ? [results] : all));
    },
    [FILE]: () => new Response('{"passed":41,"failed":2}'),
  });
  expect(await screen.findByText("41 passed, 2 failed")).toBeTruthy();
  expect(await screen.findByRole("link", { name: "coverage" })).toBeTruthy();
});
