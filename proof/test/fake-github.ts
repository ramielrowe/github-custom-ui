import { createSign, generateKeyPairSync, type KeyObject } from "node:crypto";
import sodium from "libsodium-wrappers";
import type { Fetch } from "../src/github.ts";
import type { Proof } from "../src/proof.ts";

export const ORG = "test-org";
export const REPO = "test-org/custom-ui-test";
export const HEAD = "a".repeat(40);
export const PARENT = "b".repeat(40);
export const PUBLIC_URL = "https://proof.example";

const RUN_EVENTS = [
  ["workflow_run", "requested"],
  ["workflow_job", "queued"],
  ["workflow_run", "in_progress"],
  ["workflow_job", "in_progress"],
  ["workflow_job", "completed"],
] as const;

type Handler = (body: any, token: string) => unknown;
const missing = () => Response.json({ message: "Not Found" }, { status: 404 });

/** Stands in for the parts of GitHub that the program calls, including starting and finishing runs. */
export class FakeGitHub {
  readonly key: KeyObject;
  readonly #publicKey: KeyObject;
  readonly calls: { method: string; path: string; token: string; body: any }[] = [];
  /** Receives webhooks. Set it to the program under test. */
  proof: Proof | undefined;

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
  nextRun = 100;
  installed = true;
  /** Changes how runs behave, to act out what could go wrong. */
  asks = true;
  obeys = true;
  conclusion: string | undefined;
  actor = "alice";
  dropEvent = "";
  branchJob = { steps: [] as { name: string }[], message: 'Branch "not-main" is not allowed to deploy to test-production' };
  beforeDispatchReturns: (runId: number) => Promise<void> = async () => {};

  readonly #branchRuns = new Set<number>();
  readonly #done = new Set<number>();
  /** An older failure that the replay check must not mistake for its own. */
  readonly missed: { id: number; guid: string; body?: object }[] = [{ id: 9_000, guid: "old-ping" }];
  /** How many times the delivery list is asked before it shows new failures. */
  listLag = 2;
  hookDown = false;
  #delivery = 0;

  /** Settings in the test repo and organization. */
  readonly settings = {
    team: false,
    members: new Set<string>(),
    teamAccess: "",
    policies: undefined as string[] | undefined,
    secret: "",
    variable: undefined as string | undefined,
    protected: false,
  };
  readonly refused = new Set<string>();
  #sealing: { publicKey: Uint8Array; privateKey: Uint8Array } | undefined;

  constructor() {
    const pair = generateKeyPairSync("rsa", { modulusLength: 2048 });
    this.key = pair.privateKey;
    this.#publicKey = pair.publicKey;
  }

  get pem(): string {
    return this.key.export({ type: "pkcs1", format: "pem" }).toString();
  }

  runToken(claims: Record<string, unknown> = {}, key = this.key): string {
    const encode = (value: object) => Buffer.from(JSON.stringify(value)).toString("base64url");
    const now = Math.floor(Date.now() / 1000);
    const body = `${encode({ alg: "RS256", kid: "k1" })}.${encode({
      iss: "https://token.actions.githubusercontent.com",
      aud: PUBLIC_URL,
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

  #send(event: string, action: string, data: object): void {
    if (this.dropEvent === `${event}.${action}`) return;
    const guid = `d${this.#delivery++}`;
    const body = { action, repository: { full_name: REPO }, ...data };
    if (this.proof!.shouldMiss(event, guid)) return void this.missed.push({ id: this.#delivery, guid, body });
    this.proof!.onWebhook(event, guid, body);
  }

  /** Acts out one attempt of a run. */
  async #play(id: number, attempt: number): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, 5));
    const run = { id, run_attempt: attempt, conclusion: null as string | null, actor: { login: this.actor } };
    const job = { id: id * 10, run_id: id, run_attempt: attempt };
    let allowed = false;
    for (const [event, action] of RUN_EVENTS) {
      if (event === "workflow_job" && action === "completed") {
        if (!this.#branchRuns.has(id) && this.asks) {
          const token = this.runToken({ run_id: String(id), run_attempt: String(attempt) });
          allowed = (await this.proof!.verifyRun(token)).outcome === "allow";
        }
        await new Promise((resolve) => setTimeout(resolve, 15));
        this.#done.add(id);
      }
      this.#send(event, action, event === "workflow_run" ? { workflow_run: run } : { workflow_job: job });
    }
    run.conclusion = this.conclusion ?? (allowed || !this.obeys ? "success" : "failure");
    this.#send("workflow_run", "completed", { workflow_run: run });
  }

  readonly #routes: [string, RegExp, (match: RegExpExecArray, ...rest: Parameters<Handler>) => unknown][] = [
    ["GET", /^\/user$/, (_m, _b, token) => ({ login: token.replace(/^token-/, "") })],
    ["POST", /^\/app-manifests\/good\/conversions$/, () => ({ id: 1, slug: "gate-test", client_id: "client", client_secret: "secret", pem: this.pem })],
    ["PATCH", /^\/app\/hook\/config$/, () => (this.hookDown ? new Response("{}", { status: 502 }) : {})],
    ["GET", /^\/app\/hook\/deliveries$/, () => this.missed.slice(0, this.listLag-- > 0 ? 1 : undefined).map(({ id, guid }) => ({ id, guid, delivered_at: new Date().toISOString(), status_code: 503 }))],
    ["POST", /^\/app\/hook\/deliveries\/(\d+)\/attempts$/, ([, id]) => {
      const [item] = this.missed.splice(this.missed.findIndex((entry) => String(entry.id) === id), 1);
      setTimeout(() => this.proof!.onWebhook("workflow_job", item!.guid, item!.body ?? {}), 5);
      return {};
    }],
    ["GET", /^\/repos\/test-org\/custom-ui-test\/installation$/, () => (this.installed ? {} : missing())],
    ["GET", /\/commits\/main$/, () => ({ sha: HEAD, parents: [{ sha: PARENT }] })],
    ["GET", /\/contents\/\.github\/gate-rules\.json$/, () => ({ content: Buffer.from(JSON.stringify(this.rules)).toString("base64") })],
    ["GET", /^\/orgs\/test-org\/teams\/test-approvers\/memberships\/(.+)$/, ([, login]) => (this.members.includes(login!) ? { state: "active" } : missing())],
    ["POST", /\/actions\/workflows\/(.+)\/dispatches$/, async ([, workflow], body) => {
      const id = this.nextRun++;
      if (workflow === "gate-branch-secret.yml") {
        if (body.ref !== "not-main") throw new Error("wrong branch");
        this.#branchRuns.add(id);
      }
      await this.beforeDispatchReturns(id);
      if (this.proof) void this.#play(id, 1);
      return body.return_run_details ? { workflow_run_id: id } : new Response(null, { status: 204 });
    }],
    ["POST", /\/actions\/runs\/(\d+)\/rerun$/, ([, id]) => {
      void this.#play(Number(id), 2);
      return new Response("{}", { status: 201 });
    }],
    ["GET", /\/actions\/runs\/(\d+)\/jobs$/, ([, id]) => ({
      jobs: [{
        id: Number(id) * 10,
        status: this.#done.has(Number(id)) ? "completed" : "in_progress",
        steps: this.#branchRuns.has(Number(id)) ? this.branchJob.steps : [],
      }],
    })],
    ["GET", /\/actions\/jobs\/(\d+)\/logs$/, ([, id]) => new Response(null, { status: this.#done.has(Number(id) / 10) ? 302 : 404 })],
    ["GET", /\/check-runs\/\d+\/annotations$/, () => (this.branchJob.message ? [{ message: this.branchJob.message }] : [])],

    // Settings that the setup step changes.
    ["GET", /^\/orgs\/test-org\/teams\/test-approvers$/, () => (this.settings.team ? {} : missing())],
    ["POST", /^\/orgs\/test-org\/teams$/, (_m, body) => { this.settings.team = body.name === "test-approvers"; return {}; }],
    ["PUT", /\/teams\/test-approvers\/memberships\/(.+)$/, ([, login]) => { this.settings.members.add(login!); return {}; }],
    ["PUT", /\/teams\/test-approvers\/repos\/test-org\/custom-ui-test$/, (_m, body) => { this.settings.teamAccess = body.permission; return new Response(null, { status: 204 }); }],
    ["PUT", /\/environments\/test-production$/, (_m, body) => {
      if (!body.deployment_branch_policy.custom_branch_policies) throw new Error("not limited");
      this.settings.policies ??= [];
      return {};
    }],
    ["GET", /\/deployment-branch-policies$/, () => ({ branch_policies: this.settings.policies!.map((name) => ({ name })) })],
    ["POST", /\/deployment-branch-policies$/, (_m, body) => { this.settings.policies!.push(body.name); return {}; }],
    ["GET", /\/environments\/test-production\/secrets\/public-key$/, async () => {
      await sodium.ready;
      this.#sealing = sodium.crypto_box_keypair();
      return { key_id: "7", key: Buffer.from(this.#sealing.publicKey).toString("base64") };
    }],
    ["PUT", /\/environments\/test-production\/secrets\/DUMMY_SECRET$/, (_m, body) => {
      const sealed = Buffer.from(body.encrypted_value, "base64");
      this.settings.secret = Buffer.from(sodium.crypto_box_seal_open(sealed, this.#sealing!.publicKey, this.#sealing!.privateKey)).toString();
      return new Response(null, { status: 201 });
    }],
    ["GET", /\/actions\/variables\/BACKEND_URL$/, () => (this.settings.variable === undefined ? missing() : {})],
    ["POST", /\/actions\/variables$/, (_m, body) => { this.settings.variable = body.value; return new Response("{}", { status: 201 }); }],
    ["PATCH", /\/actions\/variables\/BACKEND_URL$/, (_m, body) => { this.settings.variable = body.value; return new Response(null, { status: 204 }); }],
    ["GET", /\/rules\/branches\/main$/, () => (this.settings.protected ? [{ type: "pull_request" }] : [])],
    ["POST", /\/rulesets$/, (_m, body) => { this.settings.protected = body.enforcement === "active"; return new Response("{}", { status: 201 }); }],
  ];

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
    this.calls.push({ method, path: url.pathname, token, body });
    if (this.refused.has(`${method} ${url.pathname.split("/").at(-1)}`)) {
      return Response.json({ message: "Resource not accessible by personal access token" }, { status: 403 });
    }
    for (const [verb, pattern, run] of this.#routes) {
      const match = verb === method ? pattern.exec(url.pathname) : null;
      if (!match) continue;
      const result = await run(match, body, token);
      return result instanceof Response ? result : Response.json(result);
    }
    return Response.json({ message: `unexpected ${method} ${url.pathname}` }, { status: 500 });
  };
}
