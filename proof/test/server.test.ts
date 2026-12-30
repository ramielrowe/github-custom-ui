import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { mkdtemp, readdir, readFile, stat } from "node:fs/promises";
import { createServer, request as httpRequest, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { promisify } from "node:util";
import { Gate } from "../src/gate.ts";
import { pageServer, publicServer } from "../src/server.ts";
import { tunnelUrl } from "../src/tunnel.ts";
import { FakeGitHub, HEAD, ORG, PUBLIC_URL } from "./fake-github.ts";

const PAGE = 18788;
const pageUrl = `http://127.0.0.1:${PAGE}`;
const timing = { logDelayMs: 1, pollMs: 1, runTimeoutMs: 1000, eventTimeoutMs: 200 };
const github = new FakeGitHub();
let dataDir: string;
let gate: Gate;
let open: Server;
let page: Server;
let oidc: Server;
let oidcRun = "";
const url = (server: Server) => `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
const listen = (server: Server, port = 0) =>
  new Promise<Server>((resolve) => server.listen(port, "127.0.0.1", () => resolve(server)));
const makeGate = (change: { publicUrl?: string; repo?: string; org?: string } = {}) =>
  new Gate({ org: ORG, repo: "custom-ui-test", publicUrl: PUBLIC_URL, dataDir, timing, ...change }, github.fetch);

before(async () => {
  dataDir = await mkdtemp(join(tmpdir(), "gate-data-"));
  gate = makeGate();
  open = await listen(publicServer(gate));
  page = await listen(pageServer(gate, PAGE), PAGE);
  oidc = await listen(
    createServer((request, response) => {
      assert.equal(new URL(request.url!, "http://x").searchParams.get("audience"), url(open));
      response.end(JSON.stringify({ value: github.runToken({ run_id: oidcRun }) }));
    }),
  );
});
after(() => [open, page, oidc].forEach((server) => server.close()));

const cookieOf = (response: Response) => response.headers.get("set-cookie")!.split(";")[0]!;
const get = async (cookie = "") => (await fetch(`${pageUrl}/`, { headers: { cookie } })).text();
const post = (path: string, cookie: string, form: Record<string, string> = {}, origin = pageUrl) =>
  fetch(pageUrl + path, { method: "POST", redirect: "manual", headers: { cookie, origin }, body: new URLSearchParams(form) });

async function signIn(login: string): Promise<string> {
  const start = await fetch(`${pageUrl}/auth/start`, { redirect: "manual" });
  const query = new URL(start.headers.get("location")!).searchParams;
  assert.equal(query.get("code_challenge_method"), "S256");
  const back = `${pageUrl}/auth/callback?code=${login}&state=`;
  const headers = { cookie: cookieOf(start) };
  assert.equal((await fetch(`${back}wrong`, { headers })).status, 400);
  // Without the cookie it is another browser. The state still works for the right one.
  assert.equal((await fetch(back + query.get("state"))).status, 400);
  const done = await fetch(back + query.get("state"), { redirect: "manual", headers });
  assert.equal(done.status, 303);
  assert.equal(createHash("sha256").update(github.verifiers.at(-1)!).digest("base64url"), query.get("code_challenge"));
  return cookieOf(done);
}

test("from nothing to finished checks, through the page", async () => {
  // Step 1: the app.
  assert.equal((await fetch(`${url(open)}/gate/verify`, { method: "POST" })).status, 503);
  assert.equal((await fetch(`${pageUrl}/auth/start`)).status, 404);
  const first = await fetch(`${pageUrl}/`);
  const html = await first.text();
  assert.match(html, /action="https:\/\/github\.com\/organizations\/test-org\/settings\/apps\/new\?state=/);
  const manifest = JSON.parse(/name="manifest" value="([^"]+)"/.exec(html)![1]!.replace(/&#(\d+);/g, (_, code) => String.fromCharCode(code)));
  assert.equal(manifest.hook_attributes.url, `${PUBLIC_URL}/webhooks/github`);
  assert.equal(manifest.public, false);
  assert.deepEqual(manifest.default_permissions, { actions: "write", checks: "read", contents: "read", deployments: "read", members: "read" });
  const state = /\?state=([\w-]+)/.exec(html)![1];
  assert.equal((await fetch(`${pageUrl}/app/created?code=good&state=${state}`)).status, 400);
  // A second tab does not end the first one's trip, and a hiccup does not lead to a second app.
  assert.match(await get(cookieOf(first)), new RegExp(state!));
  github.hookDown = true;
  const created = await fetch(`${pageUrl}/app/created?code=good&state=${state}`, { redirect: "manual", headers: { cookie: cookieOf(first) } });
  assert.equal(created.status, 502);
  assert.match(await get(), /The saved app is not working/);
  github.hookDown = false;
  await get();
  assert.deepEqual(await readdir(dataDir), ["app.json"]);
  assert.equal((await stat(join(dataDir, "app.json"))).mode & 0o777, 0o600);
  github.proof = gate.proof;

  // Steps 2 and 3: install and sign in.
  github.installed = false;
  assert.match(await get(), /https:\/\/github\.com\/apps\/gate-test\/installations\/new/);
  github.installed = true;
  assert.match(await get(), /Sign in with GitHub/);
  const alice = await signIn("alice");

  // Step 4: the repo. A step that fails is shown, and trying again finishes the job.
  const form = await get(alice);
  assert.match(form, /personal-access-tokens\/new\?[^"]*target_name=test-org/);
  assert.equal((await post("/run", alice)).status, 400);
  assert.match(await (await post("/setup", alice, { token: "token-bob" })).text(), /belongs to bob/);
  assert.equal(github.settings.team, false);
  github.refused.add("POST rulesets");
  await post("/setup", alice, { token: "token-alice" });
  assert.match(await get(alice), /Resource not accessible by personal access token/);
  github.refused.clear();
  assert.equal((await post("/setup", alice, { token: "token-alice" })).status, 303);
  const { members, secret, ...settings } = github.settings;
  assert.deepEqual([...members], ["alice"]);
  assert.match(secret, /^[0-9a-f]{32}$/);
  assert.deepEqual(settings, { team: true, teamAccess: "push", policies: ["main"], variable: PUBLIC_URL, protected: true });
  for (const file of await readdir(dataDir)) assert.doesNotMatch(await readFile(join(dataDir, file), "utf8"), /token-alice/);

  // The checks.
  assert.equal((await post("/run", alice, {}, "https://evil.example")).status, 403);
  assert.equal((await post("/run", "")).status, 401);
  assert.equal((await post("/run", alice)).status, 303);
  assert.match(await get(alice), /http-equiv="refresh"/);
  assert.equal((await post("/run", alice)).status, 400);
  while (gate.proof!.progress) await new Promise((resolve) => setTimeout(resolve, 5));
  const done = await get(alice);
  assert.match(done, /Paste this into the chat/);
  assert.doesNotMatch(done, /not run|class="fail"|http-equiv="refresh"/);
});

test("a restart keeps the app, and a new tunnel address means setting up the repo again", async () => {
  const same = makeGate();
  await same.resume();
  assert.equal(same.proof!.config.clientId, "client");
  assert.equal(same.isSetUp(), true);
  const moved = makeGate({ publicUrl: "https://moved.example" });
  await moved.resume();
  assert.equal(github.calls.at(-1)!.body.url, "https://moved.example/webhooks/github");
  assert.equal(moved.isSetUp(), false);
  assert.equal(makeGate({ repo: "other" }).isSetUp(), false);
  await assert.rejects(makeGate({ org: "other" }).resume(), /belongs to test-org, not other/);
});

test("overlapping retries agree on one webhook secret", async () => {
  const again = makeGate();
  const before = github.calls.length;
  await Promise.all([again.resume(), again.resume()]);
  assert.deepEqual(github.calls.slice(before).map((call) => call.body.secret), [again.proof!.config.webhookSecret]);
});

test("setup reports an environment that accepts other branches", async () => {
  github.settings.policies!.push("*");
  await gate.setUp({ login: "alice", token: "unused" }, "token-alice");
  assert.match(gate.setupSteps.find((step) => !step.ok)!.detail, /also accepts \*/);
  github.settings.policies!.pop();
});

test("the public port serves only signed webhooks and the check", async () => {
  for (const path of ["/", "/auth/start", "/setup"]) assert.equal((await fetch(url(open) + path)).status, 404);
  const body = JSON.stringify({ zen: "hi" });
  const deliver = (signature: string) =>
    fetch(`${url(open)}/webhooks/github`, {
      method: "POST",
      body,
      headers: { "x-hub-signature-256": signature, "x-github-event": "ping", "x-github-delivery": signature },
    });
  const secret = gate.proof!.config.webhookSecret;
  assert.equal((await deliver("sha256=00")).status, 401);
  assert.equal((await deliver(`sha256=${createHmac("sha256", secret).update(body).digest("hex")}`)).status, 202);
  assert.equal((await fetch(`${url(open)}/gate/verify`, { method: "POST" })).status, 401);
});

test("the page refuses other host names", async () => {
  const status = await new Promise((resolve) =>
    httpRequest({ port: PAGE, host: "127.0.0.1", headers: { host: "evil.example" } }, (r) => resolve(r.statusCode)).end(),
  );
  assert.equal(status, 421);
});

/** Runs the real shell step from the workflow file against the real server. */
async function runGateStep() {
  const file = await readFile(new URL("../repo-files/.github/workflows/gate-deploy.yml", import.meta.url), "utf8");
  const step = /name: Check approval[\s\S]*?run: \|\n([\s\S]*?)\n\n/.exec(file)![1]!;
  const cwd = await mkdtemp(join(tmpdir(), "gate-"));
  const output = join(cwd, "output");
  const env = {
    ...process.env,
    NO_PROXY: "127.0.0.1",
    no_proxy: "127.0.0.1",
    BACKEND_URL: url(open),
    ACTIONS_ID_TOKEN_REQUEST_URL: `${url(oidc)}/token?api-version=1`,
    ACTIONS_ID_TOKEN_REQUEST_TOKEN: "request-token",
    GITHUB_OUTPUT: output,
  };
  const { stdout } = await promisify(execFile)("bash", ["-c", step], { cwd, env });
  return { stdout, output: await readFile(output, "utf8") };
}

test("the workflow step gets the approved commit, or stops", async () => {
  const proof = gate.proof!;
  const approval = proof.approvals.request({ environment: "test-production", sha: HEAD, requestedBy: "alice" });
  Object.assign(approval, { status: "approved", runId: 7000 });
  oidcRun = "7000";
  assert.equal((await runGateStep()).output, `sha=${HEAD}\n`);
  oidcRun = "7001";
  await assert.rejects(runGateStep(), (error: { stdout: string }) => {
    assert.match(error.stdout, /::error::Not approved \(403\): no approval exists for this run/);
    return true;
  });
});

test("the tunnel address is used only once the tunnel is connected", async () => {
  const answer = (ready: number, hostname: string) => tunnelUrl("http://tunnel:2000", async (input) =>
    String(input).endsWith("/ready") ? new Response("{}", { status: ready }) : Response.json({ hostname }));
  assert.equal(await answer(503, "a-b.trycloudflare.com"), undefined);
  assert.equal(await answer(200, ""), undefined);
  assert.equal(await answer(200, "a-b.trycloudflare.com"), "https://a-b.trycloudflare.com");
  assert.equal(await answer(200, "https://a-b.trycloudflare.com"), "https://a-b.trycloudflare.com");
});
