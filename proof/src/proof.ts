import { ApprovalStore, DEPLOY_ENVIRONMENT, DEPLOY_WORKFLOW, parseRules, type Approval, type Decision } from "./approvals.ts";
import { appJwt, GitHub, GitHubError, type Fetch } from "./github.ts";
import { KeysUnavailable, OidcVerifier } from "./oidc.ts";
import { Results, type CheckId, type Outcome } from "./results.ts";
import { missedDeliveries, parseDeliveries } from "./webhooks.ts";

export interface Config {
  org: string;
  /** Name of the test repo in the organization. */
  repo: string;
  appId: string;
  clientId: string;
  clientSecret: string;
  privateKey: string;
  /** The tunnel address, with no trailing slash. */
  publicUrl: string;
  webhookSecret: string;
  timing?: Partial<typeof TIMING>;
}

export interface User {
  login: string;
  token: string;
}

/** An error whose message is safe and useful to show on the page. */
export class UserError extends Error {}

interface Run {
  id: number;
  run_attempt: number;
  conclusion: string | null;
  actor: { login: string };
}

interface RunEvent {
  action?: string;
  repository?: { full_name: string };
  workflow_run?: Run;
  workflow_job?: { id: number; run_id: number; run_attempt: number };
}

const RULES_PATH = ".github/gate-rules.json";
const BRANCH_WORKFLOW = "gate-branch-secret.yml";
/** A branch that the environment does not accept. */
const OTHER_BRANCH = "not-main";
const LOCKED_ENVIRONMENT = "test-locked";
const REQUIRED_EVENTS = [
  "workflow_run.requested",
  "workflow_run.in_progress",
  "workflow_run.completed",
  "workflow_job.queued",
  "workflow_job.in_progress",
  "workflow_job.completed",
];
const TIMING = {
  /** Wait before reading logs, so the job is in its slow step. */
  logDelayMs: 20_000,
  pollMs: 1_000,
  runTimeoutMs: 10 * 60_000,
  eventTimeoutMs: 60_000,
};

export class Proof {
  readonly config: Config;
  readonly github: GitHub;
  readonly approvals = new ApprovalStore();
  readonly results = new Results();
  readonly log: string[] = [];
  readonly repo: string;
  /** What the checks are doing now, or undefined when they are not running. */
  progress: string | undefined;
  finished = false;
  readonly #timing: typeof TIMING;
  readonly #oidc: OidcVerifier;
  readonly #denials = new Map<string, string>();
  readonly #events = new Map<string, Set<string>>();
  readonly #completed = new Map<string, Run>();
  readonly #seenDeliveries = new Set<string>();
  readonly #replayed = new Set<string>();
  #missNextJob = false;

  constructor(config: Config, fetchImpl: Fetch = fetch) {
    this.config = config;
    this.github = new GitHub(fetchImpl);
    this.repo = `${config.org}/${config.repo}`;
    this.#timing = { ...TIMING, ...config.timing };
    this.#oidc = new OidcVerifier(fetchImpl, config.publicUrl);
  }

  note(message: string): void {
    const line = `${new Date().toISOString().slice(11, 19)} ${message}`;
    this.log.unshift(line);
    this.log.length = Math.min(this.log.length, 200);
    console.log(line);
  }

  #record(check: CheckId, outcome: Outcome, detail: string): void {
    this.results.set(check, outcome, detail);
    this.note(`${outcome.toUpperCase()} ${check}: ${detail}`);
  }

  #jwt(): string {
    return appJwt(this.config.appId, this.config.privateKey);
  }

  /** Points the app at this program and gives it a fresh webhook secret. */
  async connectWebhook(): Promise<void> {
    await this.github.json(this.#jwt(), "PATCH", "/app/hook/config", {
      url: `${this.config.publicUrl}/webhooks/github`,
      content_type: "json",
      secret: this.config.webhookSecret,
      insecure_ssl: "0",
    });
    this.note("The app's webhooks now point at this program");
  }

  async isInstalled(): Promise<boolean> {
    return (await this.github.find(this.#jwt(), `/repos/${this.repo}/installation`)) !== undefined;
  }

  async signIn(code: string, verifier: string, redirectUri: string): Promise<User> {
    const token = await this.github.exchangeCode({
      client_id: this.config.clientId,
      client_secret: this.config.clientSecret,
      code,
      code_verifier: verifier,
      redirect_uri: redirectUri,
    });
    const { login } = await this.github.json<{ login: string }>(token, "GET", "/user");
    this.note(`${login} signed in`);
    return { login, token };
  }

  async #isApprover(user: User, teams: string[]): Promise<boolean> {
    for (const team of teams) {
      const path = `/orgs/${this.config.org}/teams/${encodeURIComponent(team)}/memberships/${encodeURIComponent(user.login)}`;
      const membership = await this.github.find<{ state: string }>(user.token, path);
      if (membership?.state === "active") return true;
    }
    return false;
  }

  /** Starts the deploy as the approver, if the rules on main let them approve it. */
  async approve(user: User, approval: Approval): Promise<number> {
    const file = await this.github.json<{ content: string }>(
      user.token,
      "GET",
      `/repos/${this.repo}/contents/${RULES_PATH}?ref=main`,
    );
    const rules = parseRules(Buffer.from(file.content, "base64").toString(), approval.environment);
    if (approval.requestedBy === user.login && !rules.allowSelfApproval) {
      throw new UserError("You cannot approve your own request for this environment");
    }
    if (!(await this.#isApprover(user, rules.approvers))) {
      throw new UserError(`You are not in an approver team: ${rules.approvers.join(", ")}`);
    }
    if (approval.environment !== DEPLOY_ENVIRONMENT) {
      throw new UserError(`${approval.environment} is only for testing self-approval, so it cannot be deployed`);
    }

    // No awaits between this check and the change, so two clicks cannot both start a run.
    if (approval.status !== "requested") throw new UserError("That request was already handled");
    approval.status = "starting";
    approval.approvedBy = user.login;
    try {
      approval.runId = await this.#dispatch(user, DEPLOY_WORKFLOW, "main");
      approval.status = "approved";
      return approval.runId;
    } catch (error) {
      approval.status = "failed";
      throw error;
    }
  }

  async #dispatch(user: User, workflow: string, ref: string): Promise<number> {
    const result = await this.github.json<{ workflow_run_id?: number } | undefined>(
      user.token,
      "POST",
      `/repos/${this.repo}/actions/workflows/${workflow}/dispatches`,
      { ref, return_run_details: true },
    );
    if (!result?.workflow_run_id) throw new UserError("GitHub started the run but did not return its ID");
    this.note(`${user.login} started run ${result.workflow_run_id} of ${workflow} on ${ref}`);
    return result.workflow_run_id;
  }

  /** Runs every check in turn, as the signed-in person. */
  async runChecks(user: User): Promise<void> {
    if (this.progress) throw new UserError("The checks are already running");
    const steps: [string, CheckId, () => Promise<void>][] = [
      ["Trying to approve my own request", "selfApproval", () => this.#checkSelfApproval(user)],
      ["Deploying an approved commit", "approved", () => this.#checkApproved(user)],
      ["Starting a deploy without approval", "direct", () => this.#checkDirect(user)],
      ["Using the environment from another branch", "branchSecret", () => this.#checkBranch(user)],
    ];
    this.finished = false;
    try {
      for (const [index, [name, check, run]] of steps.entries()) {
        this.progress = `${name} (${index + 1} of ${steps.length})`;
        try {
          await run();
        } catch (error) {
          this.#record(check, "info", `Could not finish: ${(error as Error).message}`);
        }
      }
      this.finished = true;
    } finally {
      this.progress = undefined;
    }
  }

  async #checkSelfApproval(user: User): Promise<void> {
    const sha = await this.#commitToDeploy(user);
    const approval = this.approvals.request({ environment: LOCKED_ENVIRONMENT, sha, requestedBy: user.login });
    try {
      await this.approve(user, approval);
      this.#record("selfApproval", "fail", `${user.login} approved their own request`);
    } catch (error) {
      if (!(error instanceof UserError)) throw error;
      const refused = /your own request/.test(error.message);
      this.#record("selfApproval", refused ? "pass" : "fail", `${user.login} was told: ${error.message}`);
    }
  }

  /** The commit before the newest one, to show that a deploy uses what was approved and not what is newest. */
  async #commitToDeploy(user: User): Promise<string> {
    const path = `/repos/${this.repo}/commits/main`;
    const head = await this.github.json<{ sha: string; parents: { sha: string }[] }>(user.token, "GET", path);
    return head.parents[0]?.sha ?? head.sha;
  }

  async #checkApproved(user: User): Promise<void> {
    const sha = await this.#commitToDeploy(user);
    const approval = this.approvals.request({ environment: DEPLOY_ENVIRONMENT, sha, requestedBy: user.login });
    const runId = await this.approve(user, approval);
    const logs = this.#readLogs(user, runId);
    const run = await this.#completion(runId, 1);

    const allowed = approval.status === "used";
    const denial = this.#denials.get(`${runId}/1`);
    // Cancelled, or ended before asking, says nothing about the design.
    const unclear =
      run.conclusion === "cancelled" || (run.conclusion !== "success" && !allowed && denial === undefined);
    const deployed = run.conclusion === "success" && allowed;
    this.#record(
      "approved",
      deployed ? "pass" : unclear ? "info" : "fail",
      `run ${runId} ended with ${run.conclusion}, for commit ${sha.slice(0, 7)}${denial ? `: ${denial}` : ""}`,
    );
    const same = run.actor.login === approval.approvedBy;
    this.#record("identity", same ? "pass" : "fail", `GitHub shows ${run.actor.login} on run ${runId}`);
    await logs;
    await this.#checkEvents(runId);

    if (!deployed) return this.#record("rerun", "info", "Not tried, because the approved run did not deploy");
    this.progress = "Re-running the approved deploy without a new approval";
    try {
      await this.github.json(user.token, "POST", `/repos/${this.repo}/actions/runs/${runId}/rerun`);
      this.#recordRefusal("rerun", await this.#completion(runId, 2));
    } catch (error) {
      this.#record("rerun", "info", `Could not finish: ${(error as Error).message}`);
    }
  }

  async #checkEvents(runId: number): Promise<void> {
    const seen = () => this.#events.get(`${runId}/1`) ?? new Set<string>();
    const missing = () => REQUIRED_EVENTS.filter((name) => !seen().has(name));
    await this.#until(() => missing().length === 0, this.#timing.eventTimeoutMs);
    const count = REQUIRED_EVENTS.length;
    if (missing().length === 0) this.#record("webhooks", "pass", `run ${runId} sent all ${count} expected events`);
    else this.#record("webhooks", "info", `run ${runId} did not send: ${missing().join(", ")}`);
  }

  /** Does what someone would do by starting the workflow on GitHub. Also misses one webhook on purpose. */
  async #checkDirect(user: User): Promise<void> {
    this.#missNextJob = true;
    try {
      const runId = await this.#dispatch(user, DEPLOY_WORKFLOW, "main");
      this.#recordRefusal("direct", await this.#completion(runId, 1));
    } finally {
      const missed = !this.#missNextJob;
      this.#missNextJob = false;
      this.progress = "Replaying the webhook that was missed on purpose";
      if (missed) await this.#checkReplay().catch((error: Error) => this.#record("replay", "info", error.message));
      else this.#record("replay", "info", "There was no webhook to miss");
    }
  }

  async #checkReplay(): Promise<void> {
    // GitHub can take a moment to list a failed delivery.
    const deadline = Date.now() + this.#timing.eventTimeoutMs;
    while ((await this.replayMissed()) === 0 && Date.now() < deadline) await this.#pause(this.#timing.pollMs * 5);
    const arrived = () => this.results.get("replay") !== undefined;
    if (!(await this.#until(arrived, this.#timing.eventTimeoutMs))) {
      this.#record("replay", "info", "The replayed webhook did not arrive in time");
    }
  }

  async #checkBranch(user: User): Promise<void> {
    const runId = await this.#dispatch(user, BRANCH_WORKFLOW, OTHER_BRANCH);
    await this.#completion(runId, 1);
    const { jobs } = await this.github.json<{ jobs: { id: number; steps?: { name: string }[] }[] }>(
      user.token,
      "GET",
      `/repos/${this.repo}/actions/runs/${runId}/jobs`,
    );
    if (jobs.some((job) => job.steps?.some((step) => step.name === "Environment was reachable"))) {
      return this.#record("branchSecret", "fail", `run ${runId} used the environment from another branch`);
    }
    // A job can also fail early for unrelated reasons, so look for GitHub's own explanation.
    const messages = await Promise.all(
      jobs.map(async (job) => {
        const path = `/repos/${this.repo}/check-runs/${job.id}/annotations`;
        const items = await this.github.json<{ message?: string }[]>(user.token, "GET", path);
        return items.map((item) => item.message ?? "").join("\n");
      }),
    );
    const refused = messages.length > 0 && messages.every((text) => /not allowed to deploy/i.test(text));
    this.#record(
      "branchSecret",
      refused ? "pass" : "info",
      refused
        ? `GitHub refused run ${runId}: the branch may not deploy to the environment`
        : `run ${runId} did not reach the environment, but the reason is unclear. Open the run on GitHub to check`,
    );
  }

  /** Records whether a run that should be stopped was stopped by us, carried on, or ended for another reason. */
  #recordRefusal(check: CheckId, run: Run): void {
    const denial = this.#denials.get(`${run.id}/${run.run_attempt}`);
    const stopped = run.conclusion === "failure" && denial !== undefined;
    const outcome = stopped ? "pass" : run.conclusion === "success" ? "fail" : "info";
    const detail = stopped ? `was stopped: ${denial}` : `ended with ${run.conclusion}`;
    this.#record(check, outcome, `run ${run.id} ${detail}`);
  }

  #pause(ms: number): Promise<void> {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }

  async #until(ready: () => boolean, timeoutMs: number): Promise<boolean> {
    const deadline = Date.now() + timeoutMs;
    while (!ready()) {
      if (Date.now() > deadline) return false;
      await this.#pause(this.#timing.pollMs);
    }
    return true;
  }

  async #completion(runId: number, attempt: number): Promise<Run> {
    const key = `${runId}/${attempt}`;
    if (!(await this.#until(() => this.#completed.has(key), this.#timing.runTimeoutMs))) {
      throw new Error(`no webhook said that run ${runId} finished. Open the run on GitHub to check`);
    }
    return this.#completed.get(key)!;
  }

  /** Asks GitHub to resend deliveries that never arrived, and says how many it agreed to resend. */
  async replayMissed(): Promise<number> {
    const response = await this.github.raw(this.#jwt(), "GET", "/app/hook/deliveries?per_page=100");
    const text = await response.text();
    if (!response.ok) throw new GitHubError(response.status, `GitHub answered ${response.status} to the delivery list`);
    let asked = 0;
    for (const item of missedDeliveries(parseDeliveries(text))) {
      this.#replayed.add(item.guid);
      try {
        await this.github.json(this.#jwt(), "POST", `/app/hook/deliveries/${item.id}/attempts`);
        asked++;
      } catch (error) {
        this.note(`Could not replay ${item.id}: ${(error as Error).message}`);
      }
    }
    if (asked) this.note(`Asked GitHub to replay ${asked} missed webhook(s)`);
    return asked;
  }

  /** Answers a deploy job that asks whether it may continue. */
  async verifyRun(token: string): Promise<Decision> {
    let claims;
    try {
      claims = await this.#oidc.verify(token);
    } catch (error) {
      if (error instanceof KeysUnavailable) {
        this.note(`Asked a run to retry: ${error.message}`);
        return { outcome: "retry", reason: "GitHub's signing keys could not be loaded" };
      }
      this.note(`Refused a run token: ${(error as Error).message}`);
      return { outcome: "deny", reason: "the run could not prove its identity" };
    }
    const decision = this.approvals.decide(claims, this.repo);
    const run = `${claims.run_id}/${claims.run_attempt}`;
    if (decision.outcome === "deny" && claims.repository === this.repo) this.#denials.set(run, decision.reason);
    this.note(`Run ${claims.run_id} attempt ${claims.run_attempt}: ${decision.outcome}`);
    return decision;
  }

  /** True once, for the job event that the replay check misses on purpose. */
  shouldMiss(event: string): boolean {
    if (!this.#missNextJob || event !== "workflow_job") return false;
    this.#missNextJob = false;
    this.note("Missed a webhook on purpose, to test replays");
    return true;
  }

  onWebhook(event: string, deliveryId: string, payload: RunEvent): void {
    if (this.#seenDeliveries.has(deliveryId)) return;
    this.#seenDeliveries.add(deliveryId);
    const repo = payload.repository?.full_name;
    this.note(`Webhook ${event}${payload.action ? `.${payload.action}` : ""}${repo ? ` from ${repo}` : ""}`);
    const replayed = this.#replayed.has(deliveryId);
    if (replayed) this.#record("replay", "pass", `${event} arrived after a replay`);
    if (repo !== this.repo) return;

    const runId = payload.workflow_run?.id ?? payload.workflow_job?.run_id;
    const attempt = payload.workflow_run?.run_attempt ?? payload.workflow_job?.run_attempt;
    // Replays and other attempts must not fill in for an event that never came.
    if (runId !== undefined && !replayed) {
      const key = `${runId}/${attempt}`;
      this.#events.set(key, (this.#events.get(key) ?? new Set<string>()).add(`${event}.${payload.action}`));
    }
    const run = payload.workflow_run;
    if (event === "workflow_run" && payload.action === "completed" && run) {
      this.#completed.set(`${run.id}/${run.run_attempt}`, run);
    }
  }

  /** Reads the log endpoint once while the job runs and once after it ends. */
  async #readLogs(user: User, runId: number): Promise<void> {
    const seen = (name: string) => this.#events.get(`${runId}/1`)?.has(name) ?? false;
    const read = async (check: CheckId, running: boolean) => {
      const { jobs } = await this.github.json<{ jobs: { id: number; status: string }[] }>(
        user.token,
        "GET",
        `/repos/${this.repo}/actions/runs/${runId}/jobs`,
      );
      const job = jobs[0];
      if (!job || (job.status === "in_progress") !== running) {
        return this.#record(check, "info", `The job was ${job?.status ?? "missing"} when its logs were due to be read`);
      }
      const response = await this.github.raw(user.token, "GET", `/repos/${this.repo}/actions/jobs/${job.id}/logs`);
      await response.body?.cancel();
      this.#record(check, "info", `GitHub answered ${response.status} while the job was ${job.status}`);
    };
    try {
      await this.#until(() => seen("workflow_job.in_progress") || seen("workflow_run.completed"), this.#timing.runTimeoutMs);
      await this.#pause(this.#timing.logDelayMs);
      await read("logsRunning", true);
      await this.#until(() => seen("workflow_run.completed"), this.#timing.runTimeoutMs);
      await read("logsFinished", false);
    } catch (error) {
      this.note(`Could not read the logs: ${(error as Error).message}`);
    }
  }
}
