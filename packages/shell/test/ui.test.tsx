// @vitest-environment jsdom
import ownLook from "@github-custom-ui/example-own-look";
import {
  Button,
  Card,
  Dialog,
  definePlugin,
  Field,
  Input,
  Menu,
  Tab,
  TextFilter,
} from "@github-custom-ui/sdk";
import standard from "@github-custom-ui/standard-pages";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { cloneElement, isValidElement, type ReactNode, useState } from "react";
import { expect, expectTypeOf, test, vi } from "vitest";
import { alice, failure, open, page, run } from "./open.tsx";

const show = (component: () => ReactNode, replace: Parameters<typeof definePlugin>[0]["replace"] = {}) =>
  open("/", [standard, definePlugin({ id: "a", replace: { "page.home": component, ...replace } })]);

const runPage = {
  "GET /repos/acme/web": () => Response.json({ id: 1, owner: "acme", name: "web", access: "write" }),
  "GET /repos/acme/web/runs/7": () => Response.json(run),
  "GET /repos/acme/web/runs/7/jobs": () => page(),
  "GET /repos/acme/web/runs/7/artifacts": () => page(),
};

test("one plugin gives the whole app its own look", async () => {
  const { asked } = open(
    "/repos/acme/web/runs/7",
    [standard, ownLook],
    { ...runPage, "POST /repos/acme/web/runs/7/rerun": () => new Response(null, { status: 204 }) },
    "Acme CI",
  );
  // Its own status and question are on the standard page too.
  expect((await screen.findByText("Failed")).className).toContain("bg-danger");
  expect(document.title).toBe("Run · Acme CI");
  expect(within(screen.getByRole("banner")).getByText("Acme CI")).toBeTruthy();

  const again = await screen.findByRole("button", { name: "Re-run all jobs" });
  again.focus();
  fireEvent.click(again);
  const dialog = await screen.findByRole("dialog", { name: "Run all jobs again?" });
  expect(asked("POST /repos/acme/web/runs/7/rerun")).toEqual([]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Re-run all jobs" }));
  await waitFor(() => expect(asked("POST /repos/acme/web/runs/7/rerun")).toHaveLength(1));
});

test("the menu of a person signs them out", async () => {
  const { left } = open("/", [standard, ownLook], {
    "DELETE /session": () => new Response(null, { status: 204 }),
  });
  fireEvent.click(await screen.findByRole("button", { name: alice.login }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Sign out" }));
  await waitFor(() => expect(left).toHaveLength(1));
});

test("a replaced part is replaced everywhere, also inside another one of its kind", async () => {
  show(
    () => (
      <Card>
        <Card>Inner</Card>
      </Card>
    ),
    {
      "ui.card": ({ children }) => (
        <fieldset>
          <Card>{children}</Card>
        </fieldset>
      ),
    },
  );
  await screen.findByText("Inner");
  expect(screen.getAllByRole("group")).toHaveLength(2);
});

test("a replaced field can reach into what it holds", async () => {
  show(
    () => (
      <Field label="Name">
        <Input />
      </Field>
    ),
    {
      "ui.field": ({ label, children }) => (
        <>
          <label htmlFor="own-id">{label}</label>
          {isValidElement<{ id: string }>(children) && cloneElement(children, { id: "own-id" })}
        </>
      ),
    },
  );
  expect((await screen.findByLabelText("Name")).tagName).toBe("INPUT");
});

test("an error inside a replaced part does not only blame the replacement", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const Broken = () => {
    throw new Error("broken");
  };
  show(
    () => (
      <Card>
        <Broken />
      </Card>
    ),
    { "ui.card": ({ children }) => <div>{children}</div> },
  );
  expect((await screen.findByRole("alert")).textContent).toBe(
    "This part of the plugin “a”, or something inside it, failed.",
  );
});

test("a plugin replaces what shows without a layout or a page", async () => {
  const own = definePlugin({
    id: "a",
    replace: {
      "ui.alert": ({ children }) => <em role="alert">Oh no: {children}</em>,
      "page.not-found": () => <p>Nothing here</p>,
    },
  });
  open("/", [standard, own], { "GET /session": () => failure("internal", 500) });
  expect((await screen.findByRole("alert")).textContent).toBe("Oh no: Because of internal");
  open("/nowhere", [standard, own]);
  expect(await screen.findByText("Nothing here")).toBeTruthy();
});

test("a broken replacement of an error message still leaves a message", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const broken = () => {
    throw new Error("broken");
  };
  const plugin = definePlugin({ id: "a", replace: { "ui.alert": broken, "ui.loading": broken } });
  open("/", [standard, plugin], { "GET /session": () => failure("internal", 500) });
  expect((await screen.findByRole("alert")).textContent).toBe(
    "This part of the plugin “a”, or something inside it, failed.",
  );
});

test("a dialog closes with its button or Escape, and gives the focus back", async () => {
  show(() => {
    const [isOpen, setOpen] = useState(false);
    return (
      <>
        <Button onClick={() => setOpen(true)}>Edit</Button>
        <Dialog open={isOpen} onClose={() => setOpen(false)} title="Edit it">
          <Field label="Name">
            <Input />
          </Field>
        </Dialog>
      </>
    );
  });
  const edit = await screen.findByRole("button", { name: "Edit" });
  for (const close of [
    () => fireEvent.click(screen.getByRole("button", { name: "Close" })),
    () => fireEvent.keyDown(screen.getByLabelText("Name"), { key: "Escape" }),
  ]) {
    edit.focus();
    fireEvent.click(edit);
    expect(await screen.findByRole("dialog", { name: "Edit it" })).toBeTruthy();
    close();
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(edit));
  }
});

test("a menu works with a replaced button, and leaves out what is disabled", async () => {
  const chosen: string[] = [];
  show(
    () => (
      <Menu
        label="More"
        items={[
          { label: "First", onSelect: () => chosen.push("first") },
          { label: "Second", onSelect: () => chosen.push("second"), disabled: true },
        ]}
      />
    ),
    { "ui.button": ({ variant, ...button }) => <button type="button" data-variant={variant} {...button} /> },
  );
  fireEvent.click(await screen.findByRole("button", { name: "More" }));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Second" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "First" }));
  expect(chosen).toEqual(["first"]);
});

test("a button in a form does not send it by accident", async () => {
  show(() => <Button className="mt-4">Plain</Button>);
  const button = await screen.findByRole("button", { name: "Plain" });
  expect(button.getAttribute("type")).toBe("button");
  expect(button.className).toContain("mt-4");
});

test("the tabs of a repo leave out pages that this app does not have", async () => {
  const { pages = [] } = standard;
  open("/repos/acme/web/runs", [{ ...standard, pages: pages.filter(({ title }) => title !== "Workflows") }]);
  const tabs = await screen.findByRole("navigation", { name: "Repo" });
  expect(
    within(tabs)
      .getAllByRole("link")
      .map((tab) => tab.textContent),
  ).toEqual(["Runs", "Environments", "Deployments"]);
});

test("two filters with the same label keep their own suggestions", async () => {
  show(() => (
    <>
      <TextFilter label="Repo" value="" onChange={() => {}} suggestions={["web"]} />
      <TextFilter label="Repo" value="" onChange={() => {}} suggestions={["api"]} />
    </>
  ));
  const [first, second] = await screen.findAllByLabelText("Repo");
  expect(first?.getAttribute("list")).not.toBe(second?.getAttribute("list"));
});

test("a tab needs the parameters of its page", () => {
  expectTypeOf(Tab<"/releases/$id">)
    .parameter(0)
    .toHaveProperty("params")
    .toEqualTypeOf<{ id: string }>();
});
