import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { beforeEach, test } from "node:test";
import { Proof, type User } from "../src/proof.ts";
import { missedDeliveries } from "../src/webhooks.ts";
import { FakeGitHub, HEAD, OLD, REPO } from "./fake-github.ts";

const alice: User = { login: "alice", token: "token-alice" };
const bob: User = { login: "bob", token: "token-bob" };
let github: FakeGitHub;
let proof: Proof;
let delivery = 0;

beforeEach(() => {
  github = new FakeGitHub();
  proof = new Proof(
    {
      org: "test-org",
      repos: ["custom-ui-test"],
      appId: "1",
      clientId: "client",
      clientSecret: "secret",
      privateKey: github.key.export({ type: "pkcs1", format: "pem" }).toString(),
      publicUrl: "https://proof.example",
      webhookSecret: "hook",
      logDelayMs: 0,
    },
    github.fetch,
  );
});

async function approved(commit = ""): Promise<void> {
  const { id } = await proof.request(alice, REPO, "test-production", commit);
  await proof.approve(bob, id);
}

function send(event: string, action: string, data: object) {
  return proof.onWebhook(event, `d${delivery++}`, { action, repository: { full_name: REPO }, ...data });
}

function finished(id: number, conclusion: string, extra: object = {}) {
  const run = { id, run_attempt: 1, conclusion, path: ".github/workflows/gate-deploy.yml", actor: { login: "bob" } };
  return send("workflow_run", "completed", { workflow_run: { ...run, ...extra } });
}

const outcome = (check: Parameters<Proof["results"]["get"]>[1], scope = REPO) => proof.results.get(scope, check)?.outcome;

test("an approved run gets the approved commit once, started as the approver", async () => {
  await approved(OLD);
  assert.equal(github.calls.find((call) => call.path.endsWith("/dispatches"))?.token, "token-bob");
  const decision = await proof.verifyRun(github.runToken());
  assert.equal(decision.outcome === "allow" && decision.approval.sha, OLD);
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "deny");
  await finished(100, "success");
  assert.equal(outcome("approved"), "pass");
  assert.equal(outcome("identity"), "pass");
});

test("a job that asks before GitHub returns the run ID is told to retry", async () => {
  let early = "";
  github.beforeDispatchReturns = async () => {
    early = (await proof.verifyRun(github.runToken())).outcome;
  };
  await approved();
  assert.equal(early, "retry");
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "allow");
});

test("a run started without approval is stopped", async () => {
  await proof.startWithoutApproval(alice, REPO);
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "deny");
  await finished(100, "failure");
  assert.equal(outcome("direct"), "pass");
});

test("a run that succeeds without approval is reported as a failure", async () => {
  await proof.startWithoutApproval(alice, REPO);
  await finished(100, "success");
  assert.equal(outcome("direct"), "fail");
});

test("a re-run is stopped", async () => {
  await approved();
  await proof.verifyRun(github.runToken());
  const again = await proof.verifyRun(github.runToken({ run_attempt: "2" }));
  assert.equal(again.outcome === "deny" && again.reason, "a re-run needs a new approval");
  await finished(100, "failure", { run_attempt: 2 });
  assert.equal(outcome("rerun"), "pass");
});

const badClaims: Record<string, Record<string, unknown>> = {
  "another repo": { repository: "other/repo" },
  "another branch": { ref: "refs/heads/try-1" },
  "another workflow": { workflow_ref: `${REPO}/.github/workflows/other.yml@refs/heads/main` },
  "another trigger": { event_name: "push" },
  "another environment": { environment: "test-locked" },
  "no environment": { environment: undefined },
  "another audience": { aud: "https://elsewhere.example" },
  "another issuer": { iss: "https://elsewhere.example" },
  "an expired token": { exp: 1 },
  "no expiry": { exp: undefined },
};
for (const [name, claims] of Object.entries(badClaims)) {
  test(`the check refuses ${name}`, async () => {
    await approved();
    assert.equal((await proof.verifyRun(github.runToken(claims))).outcome, "deny");
    assert.equal((await proof.verifyRun(github.runToken())).outcome, "allow");
  });
}

test("the check refuses a token signed by someone else", async () => {
  await approved();
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  assert.equal((await proof.verifyRun(github.runToken({}, privateKey))).outcome, "deny");
  assert.equal((await proof.verifyRun("not.a.token")).outcome, "deny");
});

test("self-approval is refused unless the rules allow it", async () => {
  const locked = await proof.request(alice, REPO, "test-locked", "");
  await assert.rejects(proof.approve(alice, locked.id), /your own request/);
  assert.equal(outcome("selfApproval"), "pass");
  const open = await proof.request(alice, REPO, "test-production", "");
  await proof.approve(alice, open.id);
  assert.equal(open.status, "approved");
});

test("only approver team members can approve, and only once", async () => {
  const item = await proof.request(alice, REPO, "test-production", "");
  await assert.rejects(proof.approve({ login: "mallory", token: "token-mallory" }, item.id), /approver team/);
  const results = await Promise.allSettled([proof.approve(bob, item.id), proof.approve(bob, item.id)]);
  assert.deepEqual(results.map((result) => result.status).sort(), ["fulfilled", "rejected"]);
  assert.equal(github.calls.filter((call) => call.path.endsWith("/dispatches")).length, 1);
});

test("requests need a commit that is on main", async () => {
  assert.equal((await proof.request(alice, REPO, "test-production", "")).sha, HEAD);
  await assert.rejects(proof.request(alice, REPO, "test-production", "c".repeat(40)), /not on the main branch/);
  await assert.rejects(proof.request(alice, REPO, "test-production", "../x"), /40-character/);
  await assert.rejects(proof.request(alice, "other/repo", "test-production", ""), /not part of the test/);
});

test("webhook coverage, replays and duplicates are tracked", async () => {
  await approved();
  await proof.verifyRun(github.runToken());
  for (const action of ["requested", "in_progress"]) await send("workflow_run", action, { workflow_run: { id: 100, run_attempt: 1 } });
  for (const action of ["queued", "in_progress", "completed"]) {
    if (action === "completed") github.jobStatus = "completed";
    await send("workflow_job", action, { workflow_job: { id: 7, run_id: 100, run_attempt: 1 } });
  }
  assert.equal(outcome("webhooks"), undefined);
  await finished(100, "success");
  assert.equal(outcome("webhooks"), "pass");
  assert.match(proof.results.get(REPO, "logsRunning")!.detail, /404 while the job was in_progress/);
  assert.match(proof.results.get(REPO, "logsFinished")!.detail, /302 while the job was completed/);

  const now = new Date().toISOString();
  github.deliveries = `[{"id":123456789012345679,"guid":"lost","delivered_at":"${now}","status_code":502}]`;
  assert.equal(await proof.replayMissed(), 1);
  assert.equal(github.calls.at(-1)!.path, "/app/hook/deliveries/123456789012345679/attempts");
  await proof.onWebhook("ping", "lost", {});
  assert.equal(outcome("replay", "app"), "pass");
});

test("only events that never arrived are replayed", () => {
  const now = Date.now();
  const at = (days: number) => new Date(now - days * 86_400_000).toISOString();
  const picked = missedDeliveries(
    [
      { id: "1", guid: "retried", delivered_at: at(1), status_code: 502 },
      { id: "2", guid: "retried", delivered_at: at(0), status_code: 202 },
      { id: "3", guid: "lost", delivered_at: at(1), status_code: 0 },
      { id: "4", guid: "too-old", delivered_at: at(4), status_code: 502 },
    ],
    now,
  );
  assert.deepEqual(picked.map((item) => item.id), ["3"]);
});

const REFUSED = { message: 'Branch "try-1" is not allowed to deploy to test-production due to environment protection rules.' };
const branchCases = [
  { name: "refused by GitHub", steps: [], annotations: [REFUSED], conclusion: "failure", expected: "pass" },
  { name: "failed in setup", steps: [{ name: "Set up job" }], annotations: [], conclusion: "failure", expected: "info" },
  { name: "cancelled", steps: [], annotations: [], conclusion: "cancelled", expected: "info" },
  { name: "ran", steps: [{ name: "Environment was reachable" }], annotations: [], conclusion: "success", expected: "fail" },
];
for (const { name, steps, annotations, conclusion, expected } of branchCases) {
  test(`the branch check reports ${expected} when the job was ${name}`, async () => {
    await proof.signIn("alice", "v", "r");
    github.jobs = [{ id: 9, conclusion, steps }];
    github.annotations = annotations;
    await finished(5, conclusion, { path: ".github/workflows/gate-branch-secret.yml@refs/heads/try-1" });
    assert.equal(outcome("branchSecret"), expected);
  });
}

test("a re-run is refused even if the first attempt never asked", async () => {
  await approved();
  assert.equal((await proof.verifyRun(github.runToken({ run_attempt: "2" }))).outcome, "deny");
});

test("runs that fail for unrelated reasons do not count as stopped", async () => {
  await proof.startWithoutApproval(alice, REPO);
  await finished(100, "failure");
  assert.equal(outcome("direct"), "info");
  await approved();
  await finished(101, "failure", { run_attempt: 2 });
  assert.equal(outcome("rerun"), "info");
});

test("an approved run must check in and succeed, and must show the approver", async () => {
  await approved();
  await finished(100, "success", { actor: { login: "someone-else" } });
  assert.equal(outcome("approved"), "fail");
  assert.equal(outcome("identity"), "fail");
});

test("events from a re-run do not fill gaps", async () => {
  await approved();
  const run = (run_attempt: number) => ({ workflow_run: { id: 100, run_attempt } });
  const job = (run_attempt: number) => ({ workflow_job: { id: 7, run_id: 100, run_attempt } });
  await send("workflow_run", "requested", run(1));
  for (const action of ["queued", "in_progress", "completed"]) await send("workflow_job", action, job(1));
  await send("workflow_run", "in_progress", run(2));
  await finished(100, "success");
  assert.equal(outcome("webhooks"), undefined);
});

test("a valid run is told to retry while GitHub's keys cannot be loaded", async () => {
  await approved();
  github.keysDown = true;
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "retry");
  github.keysDown = false;
  const [other, own] = await Promise.all([
    proof.verifyRun(github.runToken({ run_id: "55" })),
    proof.verifyRun(github.runToken()),
  ]);
  assert.deepEqual([other.outcome, own.outcome], ["deny", "allow"]);
  assert.equal(github.keyLoads, 2);
});

test("the self-approval environment never deploys", async () => {
  const locked = await proof.request(alice, REPO, "test-locked", "");
  await assert.rejects(proof.approve(bob, locked.id), /cannot be deployed/);
  assert.equal(github.calls.filter((call) => call.path.endsWith("/dispatches")).length, 0);
});

test("a repo outside the test is refused even with a matching approval", () => {
  const approval = proof.approvals.request({ repo: "o/r", environment: "test-production", sha: HEAD, requestedBy: "alice" });
  Object.assign(approval, { status: "approved", runId: 100 });
  const claims = { ...JSON.parse(Buffer.from(github.runToken().split(".")[1]!, "base64url").toString()) };
  claims.repository = "o/r";
  claims.workflow_ref = "o/r/.github/workflows/gate-deploy.yml@refs/heads/main";
  assert.equal(proof.approvals.decide(claims, [REPO]).outcome, "deny");
  assert.equal(proof.approvals.decide(claims, ["o/r"]).outcome, "allow");
});

test("a replayed event does not fill a gap", async () => {
  await approved();
  const run = { workflow_run: { id: 100, run_attempt: 1 } };
  await send("workflow_run", "requested", run);
  for (const action of ["queued", "in_progress", "completed"]) {
    await send("workflow_job", action, { workflow_job: { id: 7, run_id: 100, run_attempt: 1 } });
  }
  const now = new Date().toISOString();
  github.deliveries = `[{"id":5,"guid":"late","delivered_at":"${now}","status_code":502}]`;
  await proof.replayMissed();
  await proof.onWebhook("workflow_run", "late", { action: "in_progress", repository: { full_name: REPO }, ...run } as never);
  await finished(100, "success");
  assert.equal(outcome("webhooks"), undefined);
});

for (const [conclusion, checkedIn, expected] of [
  ["cancelled", true, "info"],
  ["failure", false, "info"],
  ["failure", true, "fail"],
] as const) {
  test(`an approved run that ends in ${conclusion}, ${checkedIn ? "after" : "before"} checking in, gives ${expected}`, async () => {
    await approved();
    if (checkedIn) await proof.verifyRun(github.runToken());
    await finished(100, conclusion);
    assert.equal(outcome("approved"), expected);
  });
}
