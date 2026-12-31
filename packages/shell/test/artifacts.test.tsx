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
      return passed;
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
    [LIST]: () => page({ ...artifact, name: "test-results" }),
    [FILE]: () => new Response('{"passed":41,"failed":2}'),
  });
  expect(await screen.findByText("41 passed, 2 failed")).toBeTruthy();
});
