import type { Plugin, Repo, Run } from "@github-custom-ui/sdk";
import { createClient, createRegistry } from "@github-custom-ui/sdk/shell";
import { focusManager, onlineManager } from "@tanstack/react-query";
import { cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, vi } from "vitest";
import { App } from "../src/app.tsx";

export const alice = { id: 1, login: "alice", avatarUrl: "https://avatars.githubusercontent.com/u/1" };
export const signedIn = { status: "signed_in", person: alice, organization: "acme", disabledActions: [] };
export const web: Repo = {
  id: 1,
  owner: "acme",
  name: "web",
  access: "write",
  archived: false,
  defaultBranch: "main",
  private: true,
  url: "https://github.com/acme/web",
};
export const run: Run = {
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

export const page = (...items: unknown[]) => Response.json({ items, nextCursor: null });
export const failure = (code: string, status: number) =>
  Response.json({ error: { code, message: `Because of ${code}`, retryAt: null } }, { status });

export type Backend = Record<string, (request: Request) => Response | Promise<Response>>;

/** Opens the app at an address. The backend answers by method and path, and records what it was asked. */
export function open(address: string, plugins: Plugin[], answers: Backend = {}, title?: string) {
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
  render(<App api={api} registry={createRegistry(plugins, title)} leaveFor={leaveFor} />);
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
