import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { beforeEach, test } from "node:test";
import { Proof, type User } from "../src/proof.ts";
import { CHECKS, type CheckId } from "../src/results.ts";
import { missedDeliveries, parseDeliveries } from "../src/webhooks.ts";
import { FakeGitHub, HEAD, ORG, PARENT, PUBLIC_URL, REPO } from "./fake-github.ts";

const alice: User = { login: "alice", token: "token-alice" };
const bob: User = { login: "bob", token: "token-bob" };
let github: FakeGitHub;
let proof: Proof;

beforeEach(() => {
  github = new FakeGitHub();
  proof = new Proof(
    {
      org: ORG,
      repo: "custom-ui-test",
      appId: "1",
      clientId: "client",
      clientSecret: "secret",
      privateKey: github.pem,
      publicUrl: PUBLIC_URL,
      webhookSecret: "hook",
      timing: { logDelayMs: 1, pollMs: 1, runTimeoutMs: 300, eventTimeoutMs: 100 },
    },
    github.fetch,
  );
});

const request = (environment = "test-production") =>
  proof.approvals.request({ environment, sha: HEAD, requestedBy: "alice" });
/** An approved run whose events the test controls, because the fake does not play it. */
const approved = () => proof.approve(bob, request());
const outcome = (check: CheckId) => proof.results.get(check)?.outcome;
async function run(change: Partial<FakeGitHub> = {}) {
  Object.assign(github, { proof, ...change });
  await proof.runChecks(alice);
}

test("one click runs every check and all of them pass", async () => {
  await run();
  const expected = Object.keys(CHECKS).map((check) => [check, check.startsWith("logs") ? "info" : "pass"]);
  assert.deepEqual(Object.fromEntries(expected), Object.fromEntries(expected.map(([check]) => [check, outcome(check as CheckId)])));
  assert.match(proof.results.get("logsRunning")!.detail, /404 while the job was in_progress/);
  assert.match(proof.results.get("logsFinished")!.detail, /302 while the job was completed/);
  assert.match(proof.results.get("approved")!.detail, new RegExp(PARENT.slice(0, 7)));
  assert.ok(github.calls.filter((call) => call.path.endsWith("/dispatches")).every((call) => call.token === "token-alice"));
  assert.equal(proof.finished, true);
  assert.equal(proof.progress, undefined);
});

test("runs that carry on without approval are reported as failures", async () => {
  await run({ obeys: false });
  assert.deepEqual([outcome("direct"), outcome("rerun")], ["fail", "fail"]);
});

test("runs that fail without asking do not count as stopped", async () => {
  await run({ asks: false });
  assert.deepEqual([outcome("direct"), outcome("approved"), outcome("rerun")], ["info", "info", "info"]);
});

test("an approved run that succeeds without asking is a failure", async () => {
  await run({ asks: false, obeys: false });
  assert.equal(outcome("approved"), "fail");
});

for (const [conclusion, expected] of [["cancelled", "info"], ["failure", "fail"]] as const) {
  test(`an approved run that ends in ${conclusion} after checking in gives ${expected}`, async () => {
    await run({ conclusion });
    assert.equal(outcome("approved"), expected);
  });
}

test("a run shown as someone else's is a failure", async () => {
  await run({ actor: "someone-else" });
  assert.equal(outcome("identity"), "fail");
});

test("an event that never comes is named", async () => {
  await run({ dropEvent: "workflow_job.queued" });
  assert.equal(outcome("webhooks"), "info");
  assert.match(proof.results.get("webhooks")!.detail, /did not send: workflow_job\.queued/);
});

test("a run that never reports back does not block the other checks", async () => {
  await run({ dropEvent: "workflow_run.completed" });
  assert.match(proof.results.get("approved")!.detail, /no webhook said that run/);
  assert.equal(outcome("selfApproval"), "pass");
  assert.equal(outcome("branchSecret"), "info");
  assert.equal(proof.finished, true);
});

test("self-approval that is wrongly allowed is a failure", async () => {
  const open = { approvers: ["test-approvers"], allowSelfApproval: true };
  await run({ rules: { environments: { "test-production": open, "test-locked": open } } });
  assert.equal(outcome("selfApproval"), "fail");
});

for (const [name, branchJob, expected] of [
  ["failed for another reason", { steps: [{ name: "Set up job" }], message: "" }, "info"],
  ["ran", { steps: [{ name: "Environment was reachable" }], message: "" }, "fail"],
] as const) {
  test(`the branch check gives ${expected} when the job ${name}`, async () => {
    await run({ branchJob: branchJob as never });
    assert.equal(outcome("branchSecret"), expected);
  });
}

test("the checks cannot run twice at once", async () => {
  const first = run();
  await assert.rejects(proof.runChecks(bob), /already running/);
  await first;
});

test("events from replays and other attempts do not fill gaps", async () => {
  github.proof = proof;
  const send = proof.onWebhook.bind(proof);
  proof.onWebhook = (event, id, payload) => {
    send(event, id, payload);
    // The same missing event, from attempt 2.
    if (payload.workflow_job) send(event, `${id}-2`, { ...payload, action: "queued", workflow_job: { ...payload.workflow_job, run_attempt: 2 } });
  };
  await run({ dropEvent: "workflow_job.queued" });
  assert.equal(outcome("webhooks"), "info");

  // Replayed deliveries keep their ID, so a late copy is recognized.
  github.missed.push({ id: 5, guid: "late" });
  await proof.replayMissed();
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(outcome("replay"), "pass");
  assert.equal(outcome("webhooks"), "info");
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

test("an approval works once, and never for a re-run", async () => {
  await approved();
  assert.equal((await proof.verifyRun(github.runToken({ run_attempt: "2" }))).outcome, "deny");
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "allow");
  assert.equal((await proof.verifyRun(github.runToken())).outcome, "deny");
});

const badClaims: Record<string, Record<string, unknown>> = {
  "another repo": { repository: "other/repo", workflow_ref: "other/repo/.github/workflows/gate-deploy.yml@refs/heads/main" },
  "another branch": { ref: "refs/heads/not-main" },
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

test("only approver team members can approve, and only once", async () => {
  const item = request();
  await assert.rejects(proof.approve({ login: "mallory", token: "token-mallory" }, item), /approver team/);
  const results = await Promise.allSettled([proof.approve(bob, item), proof.approve(bob, item)]);
  assert.deepEqual(results.map((result) => result.status).sort(), ["fulfilled", "rejected"]);
  const dispatches = github.calls.filter((call) => call.path.endsWith("/dispatches"));
  assert.deepEqual(dispatches.map((call) => call.token), ["token-bob"]);
});

test("the self-approval environment never deploys", async () => {
  await assert.rejects(proof.approve(bob, request("test-locked")), /cannot be deployed/);
  assert.equal(github.calls.filter((call) => call.path.endsWith("/dispatches")).length, 0);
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
  assert.equal(parseDeliveries('[{"id":123456789012345679}]')[0]!.id, "123456789012345679");
});
