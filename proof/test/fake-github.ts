import { createSign, generateKeyPairSync, type KeyObject } from "node:crypto";
import type { Fetch } from "../src/github.ts";

export const REPO = "test-org/custom-ui-test";
export const HEAD = "a".repeat(40);
export const OLD = "b".repeat(40);

/** Stands in for the parts of GitHub that the program calls. */
export class FakeGitHub {
  readonly key: KeyObject;
  readonly calls: { method: string; path: string; token: string; body: any }[] = [];
  readonly #publicKey: KeyObject;
  rules: unknown = {
    environments: {
      "test-production": { approvers: ["test-approvers"], allowSelfApproval: true },
      "test-locked": { approvers: ["test-approvers"] },
    },
  };
  members = ["alice", "bob"];
  keysDown = false;
  keyLoads = 0;
  verifiers: string[] = [];
  annotations: unknown[] = [];
  deliveries = "[]";
  jobs: unknown[] = [];
  jobStatus = "in_progress";
  nextRun = 100;
  beforeDispatchReturns: (runId: number) => Promise<void> = async () => {};

  constructor() {
    const pair = generateKeyPairSync("rsa", { modulusLength: 2048 });
    this.key = pair.privateKey;
    this.#publicKey = pair.publicKey;
  }

  runToken(claims: Record<string, unknown> = {}, key = this.key): string {
    const encode = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
    const now = Math.floor(Date.now() / 1000);
    const body = `${encode({ alg: "RS256", kid: "k1" })}.${encode({
      iss: "https://token.actions.githubusercontent.com",
      aud: "https://proof.example",
      exp: now + 300,
      nbf: now - 5,
      repository: REPO,
      ref: "refs/heads/main",
      workflow_ref: `${REPO}/.github/workflows/gate-deploy.yml@refs/heads/main`,
      event_name: "workflow_dispatch",
      run_id: "100",
      run_attempt: "1",
      environment: "test-production",
      ...claims,
    })}`;
    return `${body}.${createSign("RSA-SHA256").update(body).sign(key, "base64url")}`;
  }

  fetch: Fetch = async (input, init) => {
    const url = new URL(String(input));
    if (url.host === "token.actions.githubusercontent.com") {
      this.keyLoads++;
      await new Promise((resolve) => setTimeout(resolve, 5));
      if (this.keysDown) return new Response(null, { status: 503 });
      return Response.json({ keys: [{ ...this.#publicKey.export({ format: "jwk" }), kid: "k1" }] });
    }
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    if (url.host === "github.com") {
      this.verifiers.push(body.code_verifier);
      return Response.json({ access_token: `token-${body.code}` });
    }

    const method = init?.method ?? "GET";
    const token = new Headers(init?.headers).get("authorization")?.replace("Bearer ", "") ?? "";
    const path = url.pathname;
    this.calls.push({ method, path, token, body });
    const repo = `/repos/${REPO}`;

    if (path === "/user") return Response.json({ login: token.replace("token-", "") });
    if (path === `${repo}/commits/main`) return Response.json({ sha: HEAD });
    if (path === `${repo}/compare/${OLD}...main`) return Response.json({ status: "ahead" });
    if (path.startsWith(`${repo}/compare/`)) return Response.json({ status: "diverged" });
    if (path === `${repo}/contents/.github/gate-rules.json`) {
      return Response.json({ content: Buffer.from(JSON.stringify(this.rules)).toString("base64") });
    }
    if (path.startsWith("/orgs/test-org/teams/test-approvers/memberships/")) {
      return this.members.includes(path.split("/").at(-1)!)
        ? Response.json({ state: "active" })
        : Response.json({ message: "Not Found" }, { status: 404 });
    }
    if (path.endsWith("/dispatches")) {
      const runId = this.nextRun++;
      await this.beforeDispatchReturns(runId);
      if (!body.return_run_details) return new Response(null, { status: 204 });
      return Response.json({ workflow_run_id: runId });
    }
    if (path.endsWith("/rerun")) return new Response("{}", { status: 201 });
    if (path === "/app/hook/deliveries") return new Response(this.deliveries);
    if (path.startsWith("/app/hook")) return new Response("{}", { status: 202 });
    if (path.endsWith("/annotations")) return Response.json(this.annotations);
    if (path.endsWith("/logs")) return new Response(null, { status: this.jobStatus === "completed" ? 302 : 404 });
    if (path.endsWith("/jobs")) return Response.json({ jobs: this.jobs });
    if (path.includes("/actions/jobs/")) return Response.json({ status: this.jobStatus });
    return Response.json({ message: `unexpected ${method} ${path}` }, { status: 500 });
  };
}
