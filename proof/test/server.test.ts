import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { mkdtemp, readFile } from "node:fs/promises";
import { createServer, request as httpRequest, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { promisify } from "node:util";
import { Proof } from "../src/proof.ts";
import { pageServer, publicServer } from "../src/server.ts";
import { FakeGitHub, HEAD, REPO } from "./fake-github.ts";

const github = new FakeGitHub();
const proof = new Proof(
  {
    org: "test-org",
    repos: ["custom-ui-test"],
    appId: "1",
    clientId: "client",
    clientSecret: "secret",
    privateKey: "unused",
    publicUrl: "https://proof.example",
    webhookSecret: "hook",
  },
  github.fetch,
);
const PAGE = 18788;
const pageUrl = `http://127.0.0.1:${PAGE}`;
let open: Server;
let page: Server;
let oidc: Server;
const url = (server: Server) => `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
const listen = (server: Server, port = 0) =>
  new Promise<Server>((resolve) => server.listen(port, "127.0.0.1", () => resolve(server)));

before(async () => {
  open = await listen(publicServer(proof));
  page = await listen(pageServer(proof, PAGE), PAGE);
  oidc = await listen(
    createServer((request, response) => {
      const audience = new URL(request.url!, "http://x").searchParams.get("audience");
      assert.equal(audience, url(open));
      response.end(JSON.stringify({ value: github.runToken({ run_id: process.env.TEST_RUN_ID }) }));
    }),
  );
});
after(() => [open, page, oidc].forEach((server) => server.close()));

async function signIn(login: string): Promise<string> {
  const start = await fetch(`${pageUrl}/auth/start`, { redirect: "manual" });
  const query = new URL(start.headers.get("location")!).searchParams;
  const state = query.get("state")!;
  assert.equal(query.get("code_challenge_method"), "S256");
  const cookie = start.headers.get("set-cookie")!.split(";")[0]!;
  const elsewhere = await fetch(`${pageUrl}/auth/callback?code=${login}&state=wrong`, { headers: { cookie } });
  assert.equal(elsewhere.status, 400);
  const done = await fetch(`${pageUrl}/auth/callback?code=${login}&state=${state}`, {
    redirect: "manual",
    headers: { cookie },
  });
  assert.equal(done.status, 303);
  const verifier = github.verifiers.at(-1)!;
  assert.equal(createHash("sha256").update(verifier).digest("base64url"), query.get("code_challenge"));
  return done.headers.get("set-cookie")!.split(";")[0]!;
}

function post(path: string, cookie: string, form: Record<string, string>, origin = pageUrl) {
  return fetch(pageUrl + path, {
    method: "POST",
    redirect: "manual",
    headers: { cookie, origin },
    body: new URLSearchParams(form),
  });
}

test("the public port serves only signed webhooks and the check", async () => {
  for (const path of ["/", "/auth/start", "/results.json"]) assert.equal((await fetch(url(open) + path)).status, 404);
  const body = JSON.stringify({ zen: "hi" });
  const deliver = (signature: string) =>
    fetch(`${url(open)}/webhooks/github`, {
      method: "POST",
      body,
      headers: { "x-hub-signature-256": signature, "x-github-event": "ping", "x-github-delivery": signature },
    });
  assert.equal((await deliver("sha256=00")).status, 401);
  assert.equal((await deliver(`sha256=${createHmac("sha256", "hook").update(body).digest("hex")}`)).status, 202);
  assert.equal((await fetch(`${url(open)}/gate/verify`, { method: "POST" })).status, 401);
});

test("a sign-in only finishes in the browser that started it", async () => {
  const start = await fetch(`${pageUrl}/auth/start`, { redirect: "manual" });
  const state = new URL(start.headers.get("location")!).searchParams.get("state")!;
  assert.equal((await fetch(`${pageUrl}/auth/callback?code=alice&state=${state}`)).status, 400);
});

test("the page refuses other sites, other host names and signed-out people", async () => {
  const cookie = await signIn("alice");
  assert.equal((await post("/direct", cookie, { repo: REPO }, "https://evil.example")).status, 403);
  assert.equal((await post("/direct", "", { repo: REPO })).status, 401);
  const status = await new Promise((resolve) =>
    httpRequest({ port: PAGE, host: "127.0.0.1", headers: { host: "evil.example" } }, (r) => resolve(r.statusCode)).end(),
  );
  assert.equal(status, 421);
  assert.equal(github.calls.filter((call) => call.path.endsWith("/dispatches")).length, 0);
});

/** Runs the real shell step from the workflow file against the real server. */
async function runGateStep() {
  const file = await readFile(new URL("../repo-files/public/.github/workflows/gate-deploy.yml", import.meta.url), "utf8");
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

test("request, approve and deploy through the page and the workflow step", async () => {
  const alice = await signIn("alice");
  const bob = await signIn("bob");
  assert.equal((await post("/request", alice, { repo: REPO, environment: "test-production", commit: "" })).status, 303);
  const html = await (await fetch(`${pageUrl}/`, { headers: { cookie: bob } })).text();
  const id = /name="id" value="([^"]+)"/.exec(html)![1]!;
  assert.equal((await post("/approve", bob, { id })).status, 303);

  process.env.TEST_RUN_ID = String(proof.approvals.get(id)!.runId);
  const { output } = await runGateStep();
  assert.equal(output, `sha=${HEAD}\n`);

  process.env.TEST_RUN_ID = "999";
  await assert.rejects(runGateStep(), (error: { stdout: string }) => {
    assert.match(error.stdout, /::error::Not approved \(403\): no approval exists for this run/);
    return true;
  });
});
