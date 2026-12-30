// @vitest-environment jsdom
import { createClient, type Session } from "@github-custom-ui/sdk";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { App } from "../src/app.tsx";

window.scrollTo = () => {};
afterEach(cleanup);

function open(answer: (request: Request) => Response) {
  render(<App api={createClient(async (input) => answer(input as Request))} />);
}

test("asks the backend who is signed in", async () => {
  const requests: Request[] = [];
  open((request) => {
    requests.push(request);
    return Response.json({ status: "signed_out" } satisfies Session);
  });
  expect(await screen.findByText("You are not signed in.")).toBeTruthy();
  expect(requests.map((request) => new URL(request.url).pathname)).toEqual(["/api/v1/session"]);
  expect(requests[0]?.headers.has("x-custom-ui")).toBe(true);
});

test("greets the signed-in person", async () => {
  const session: Session = {
    status: "signed_in",
    person: { id: 1, login: "alice", avatarUrl: "https://example.com/a.png" },
    organization: "acme",
    disabledActions: [],
  };
  open(() => Response.json(session));
  expect(await screen.findByText("Signed in as alice.")).toBeTruthy();
});

test("says when the backend fails", async () => {
  const error = { code: "internal", message: "Something went wrong", retryAt: null };
  open(() => Response.json({ error }, { status: 500 }));
  expect((await screen.findByRole("alert")).textContent).toBe("The backend cannot be reached.");
});
