import type { Plugin } from "@github-custom-ui/sdk";
import { createRegistry } from "@github-custom-ui/sdk/shell";
import { expect, test } from "vitest";

const Nothing = () => null;
const withPage = (id: string, path: string, navigation = false): Plugin => ({
  id,
  pages: [{ path, title: "Page", component: Nothing, navigation }],
});

test.each<[string, Plugin[], string]>([
  ["the same id", [{ id: "a" }, { id: "a" }], 'Two plugins have the id "a"'],
  ["an id with spaces", [{ id: "My plugin" }], '"My plugin" is not a valid plugin id'],
  [
    "pages at the same address",
    [withPage("a", "/runs/$id"), withPage("b", "/runs/$run")],
    'Plugins "a" and "b" both have a page at "/runs/$run"',
  ],
  ["a page in the backend's part", [withPage("a", "/auth/page")], "belongs to the backend"],
  ["a path without a slash", [withPage("a", "runs")], 'the invalid path "runs"'],
  ["a path with a final slash", [withPage("a", "/runs/")], 'the invalid path "/runs/"'],
  ["a menu entry that needs parameters", [withPage("a", "/runs/$id", true)], "it needs parameters"],
  [
    "two replacements of one part",
    [
      { id: "a", replace: { "page.home": Nothing } },
      { id: "b", replace: { "page.home": Nothing } },
    ],
    'Plugins "a" and "b" both replace "page.home"',
  ],
])("refuses %s", (_case, plugins, message) => {
  expect(() => createRegistry(plugins)).toThrow(message);
});

test("slots keep the order of the plugins", () => {
  const { slots } = createRegistry([
    { id: "a", slots: { "home.main": [Nothing, Nothing] } },
    { id: "b", slots: { "home.main": [Nothing] } },
  ]);
  expect(slots.get("home.main")?.map(({ plugin }) => plugin)).toEqual(["a", "a", "b"]);
});
