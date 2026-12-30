import { ApprovalStore, DEPLOY_ENVIRONMENT, DEPLOY_WORKFLOW, parseRules, type Approval, type Decision } from "./approvals.ts";
import { appJwt, GitHub, GitHubError, type Fetch } from "./github.ts";
import { KeysUnavailable, OidcVerifier } from "./oidc.ts";
import { Results, type CheckId } from "./results.ts";
import { missedDeliveries, parseDeliveries } from "./webhooks.ts";

export interface Config {
  org: string;
  appId: string;
  clientId: string;
  clientSecret: string;
  privateKey: string;
  /** The tunnel address, with no trailing slash. */
  publicUrl: string;
  webhookSecret: string;
  /** Names of the test repos in the organization. */
  repos: string[];
  /** How long to wait before reading logs, so the job is in its slow step. */
  logDelayMs?: number;
}

export interface User {
  login: string;
  token: string;
}

/** An error whose message is safe and useful to show on the page. */
export class UserError extends Error {}

interface RunEvent {
  action?: string;
  repository?: { full_name: string };
  workflow_run?: {
    id: number;
    run_attempt: number;
    conclusion: string | null;
    path: string;
    actor: { login: string };
  };
  workflow_job?: { id: number; run_id: number; run_attempt: number };
}

const RULES_PATH = ".github/gate-rules.json";
const BRANCH_WORKFLOW = "gate-branch-secret.yml";
const REQUIRED_EVENTS = [
  "workflow_run.requested",
  "workflow_run.in_progress",
  "workflow_run.completed",
  "workflow_job.queued",
  "workflow_job.in_progress",
  "workflow_job.completed",
];

export class Proof {
  readonly config: Config;
  readonly github: GitHub;
  readonly approvals = new ApprovalStore();
  readonly results = new Results();
  readonly log: string[] = [];
  readonly repos: string[];
  readonly #oidc: OidcVerifier;
  readonly #runTokens = new Map<string, string>();
  readonly #directRuns = new Set<string>();
  readonly #denials = new Map<string, string>();
  readonly #events = new Map<string, Set<string>>();
  readonly #seenDeliveries = new Set<string>();
  readonly #replayed = new Set<string>();
  #latestToken: string | undefined;

  constructor(config: Config, fetchImpl: Fetch = fetch) {
    this.config = config;
    this.github = new GitHub(fetchImpl);
    this.#oidc = new OidcVerifier(fetchImpl, config.publicUrl);
    this.repos = config.repos.map((name) => `${config.org}/${name}`);
  }

  note(message: string): void {
    const line = `${new Date().toISOString().slice(11, 19)} ${message}`;
    this.log.unshift(line);
    this.log.length = Math.min(this.log.length, 200);
    console.log(line);
  }

  #record(scope: string, check: CheckId, outcome: "pass" | "fail" | "info", detail: string): void {
    this.results.set(scope, check, outcome, detail);
    this.note(`${outcome.toUpperCase()} ${scope}: ${detail}`);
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

  async signIn(code: string, verifier: string, redirectUri: string): Promise<User> {
    const token = await this.github.exchangeCode({
      client_id: this.config.clientId,
      client_secret: this.config.clientSecret,
      code,
      code_verifier: verifier,
      redirect_uri: redirectUri,
    });
    const { login } = await this.github.json<{ login: string }>(token, "GET", "/user");
    this.#latestToken = token;
    this.note(`${login} signed in`);
    return { login, token };
  }

  #checkRepo(repo: string): void {
    if (!this.repos.includes(repo)) throw new UserError("That repo is not part of the test");
  }

  async request(user: User, repo: string, environment: string, commit: string): Promise<Approval> {
    this.#checkRepo(repo);
    let sha = commit.trim().toLowerCase();
    if (sha) {
      if (!/^[0-9a-f]{40}$/.test(sha)) throw new UserError("Use the full 40-character commit ID");
      const { status } = await this.github.json<{ status: string }>(
        user.token,
        "GET",
        `/repos/${repo}/compare/${sha}...main`,
      );
      if (status !== "ahead" && status !== "identical") throw new UserError("That commit is not on the main branch");
    } else {
      sha = (await this.github.json<{ sha: string }>(user.token, "GET", `/repos/${repo}/commits/main`)).sha;
    }
    const approval = this.approvals.request({ repo, environment, sha, requestedBy: user.login });
    this.note(`${user.login} requested ${environment} in ${repo} at ${sha.slice(0, 7)}`);
    return approval;
  }

  async #isApprover(user: User, teams: string[]): Promise<boolean> {
    for (const team of teams) {
      try {
        const { state } = await this.github.json<{ state: string }>(
          user.token,
          "GET",
          `/orgs/${this.config.org}/teams/${encodeURIComponent(team)}/memberships/${encodeURIComponent(user.login)}`,
        );
        if (state === "active") return true;
      } catch (error) {
        if (!(error instanceof GitHubError) || error.status !== 404) throw error;
      }
    }
    return false;
  }

  async approve(user: User, id: string): Promise<void> {
    const approval = this.approvals.get(id);
    if (!approval) throw new UserError("That request no longer exists");

    const file = await this.github.json<{ content: string }>(
      user.token,
      "GET",
      `/repos/${approval.repo}/contents/${RULES_PATH}?ref=main`,
    );
    const rules = parseRules(Buffer.from(file.content, "base64").toString(), approval.environment);
    if (approval.requestedBy === user.login && !rules.allowSelfApproval) {
      this.#record(approval.repo, "selfApproval", "pass", `${user.login} could not approve their own request`);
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
    approval.needsGithubEnvironment = rules.githubEnvironment;
    try {
      approval.runId = await this.#dispatch(user, approval.repo);
      approval.status = "approved";
      this.note(`${user.login} approved run ${approval.runId} in ${approval.repo}`);
    } catch (error) {
      approval.status = "failed";
      throw error;
    }
  }

  async #dispatch(user: User, repo: string): Promise<number> {
    const result = await this.github.json<{ workflow_run_id?: number } | undefined>(
      user.token,
      "POST",
      `/repos/${repo}/actions/workflows/${DEPLOY_WORKFLOW}/dispatches`,
      { ref: "main", return_run_details: true },
    );
    if (!result?.workflow_run_id) throw new UserError("GitHub started the run but did not return its ID");
    this.#runTokens.set(`${repo}/${result.workflow_run_id}`, user.token);
    return result.workflow_run_id;
  }

  /** Does what someone would do by starting the workflow on GitHub, skipping the approval. */
  async startWithoutApproval(user: User, repo: string): Promise<void> {
    this.#checkRepo(repo);
    const runId = await this.#dispatch(user, repo);
    this.#directRuns.add(`${repo}/${runId}`);
    this.note(`${user.login} started run ${runId} in ${repo} without approval`);
  }

  async rerun(user: User, id: string): Promise<void> {
    const approval = this.approvals.get(id);
    if (!approval?.runId) throw new UserError("That request has no run yet");
    await this.github.json(user.token, "POST", `/repos/${approval.repo}/actions/runs/${approval.runId}/rerun`);
    this.note(`${user.login} asked GitHub to re-run ${approval.runId}`);
  }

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
    this.note(`Asked GitHub to replay ${asked} missed webhook(s)`);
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
    const decision = this.approvals.decide(claims, this.repos);
    const run = `${claims.repository}/${claims.run_id}`;
    if (decision.outcome === "deny") this.#denials.set(`${run}/${claims.run_attempt}`, decision.reason);
    this.note(`Run ${run} attempt ${claims.run_attempt}: ${decision.outcome}`);
    return decision;
  }

  async onWebhook(event: string, deliveryId: string, payload: RunEvent): Promise<void> {
    if (this.#seenDeliveries.has(deliveryId)) return;
    this.#seenDeliveries.add(deliveryId);
    const repo = payload.repository?.full_name;
    this.note(`Webhook ${event}${payload.action ? `.${payload.action}` : ""}${repo ? ` from ${repo}` : ""}`);
    if (this.#replayed.has(deliveryId)) this.#record("app", "replay", "pass", `${event} arrived after a replay`);
    if (!repo || !this.repos.includes(repo)) return;

    const runId = payload.workflow_run?.id ?? payload.workflow_job?.run_id;
    const attempt = payload.workflow_run?.run_attempt ?? payload.workflow_job?.run_attempt;
    // Replays and other attempts must not fill in for an event that never came.
    if (runId !== undefined && !this.#replayed.has(deliveryId)) {
      const key = `${repo}/${runId}/${attempt}`;
      const seen = this.#events.get(key) ?? new Set<string>();
      this.#events.set(key, seen.add(`${event}.${payload.action}`));
      if (REQUIRED_EVENTS.every((name) => seen.has(name))) {
        this.#record(repo, "webhooks", "pass", `run ${runId} sent all ${REQUIRED_EVENTS.length} expected events`);
      }
    }
    if (event === "workflow_run" && payload.action === "completed") await this.#runFinished(repo, payload);
    if (event === "workflow_job") await this.#readLogs(repo, payload);
  }

  async #runFinished(repo: string, { workflow_run: run }: RunEvent): Promise<void> {
    if (!run) return;
    if (run.path.split("@")[0]?.endsWith(`/${BRANCH_WORKFLOW}`)) return this.#checkBranchRun(repo, run.id);

    const key = `${repo}/${run.id}`;
    const denial = this.#denials.get(`${key}/${run.run_attempt}`);
    const approval = this.approvals.byRun(repo, run.id);
    const stopped = run.conclusion === "failure" && denial !== undefined;
    // Stopped by us, carried on regardless, or ended for some other reason.
    const refusal = stopped ? "pass" : run.conclusion === "success" ? "fail" : "info";
    const detail = stopped ? `run ${run.id} was stopped: ${denial}` : `run ${run.id} ended with ${run.conclusion}`;

    if (this.#directRuns.has(key) && run.run_attempt === 1) {
      this.#record(repo, "direct", refusal, detail);
    } else if (approval && run.run_attempt > 1) {
      this.#record(repo, "rerun", refusal, detail);
    } else if (approval) {
      const allowed = approval.status === "used";
      // Cancelled, or ended before asking, says nothing about the design.
      const unclear =
        run.conclusion === "cancelled" || (run.conclusion !== "success" && !allowed && denial === undefined);
      const deployed = run.conclusion === "success" && allowed;
      this.#record(repo, "approved", deployed ? "pass" : unclear ? "info" : "fail", `${detail}, for commit ${approval.sha.slice(0, 7)}`);
      const same = run.actor.login === approval.approvedBy;
      this.#record(repo, "identity", same ? "pass" : "fail", `GitHub shows ${run.actor.login} on run ${run.id}`);
    }
  }

  async #checkBranchRun(repo: string, runId: number): Promise<void> {
    if (!this.#latestToken) return this.note("Sign in, then re-run the branch workflow so it can be checked");
    const { jobs } = await this.github.json<{ jobs: { id: number; conclusion: string; steps?: { name: string }[] }[] }>(
      this.#latestToken,
      "GET",
      `/repos/${repo}/actions/runs/${runId}/jobs`,
    );
    const ran = jobs.some((job) => job.steps?.some((step) => step.name === "Environment was reachable"));
    if (ran) {
      return this.#record(repo, "branchSecret", "fail", `run ${runId} used the environment from another branch`);
    }
    // A job can also fail early for unrelated reasons, so look for GitHub's own explanation.
    const messages = await Promise.all(jobs.map((job) => this.#annotations(repo, job.id)));
    const refused = messages.length > 0 && messages.every((text) => /not allowed to deploy/i.test(text));
    this.#record(
      repo,
      "branchSecret",
      refused ? "pass" : "info",
      refused
        ? `GitHub refused run ${runId}: the branch may not deploy to the environment`
        : `run ${runId} did not reach the environment, but the reason is unclear. Open the run on GitHub to check`,
    );
  }

  async #annotations(repo: string, jobId: number): Promise<string> {
    try {
      const path = `/repos/${repo}/check-runs/${jobId}/annotations`;
      const items = await this.github.json<{ message?: string }[]>(this.#latestToken!, "GET", path);
      return items.map((item) => item.message ?? "").join("\n");
    } catch (error) {
      this.note(`Could not read why job ${jobId} ended: ${(error as Error).message}`);
      return "";
    }
  }

  async #readLogs(repo: string, { action, workflow_job: job }: RunEvent): Promise<void> {
    if (!job || job.run_attempt !== 1 || (action !== "in_progress" && action !== "completed")) return;
    const token = this.#runTokens.get(`${repo}/${job.run_id}`);
    if (!token || !this.approvals.byRun(repo, job.run_id)) return;
    await new Promise((resolve) => setTimeout(resolve, this.config.logDelayMs ?? 20_000));

    const path = `/repos/${repo}/actions/jobs/${job.id}`;
    const { status } = await this.github.json<{ status: string }>(token, "GET", path);
    if (action === "in_progress" && status !== "in_progress") {
      return this.note(`Job ${job.id} ended before its logs could be read mid-run`);
    }
    const response = await this.github.raw(token, "GET", `${path}/logs`);
    await response.body?.cancel();
    const check = action === "completed" ? "logsFinished" : "logsRunning";
    this.#record(repo, check, "info", `GitHub answered ${response.status} while the job was ${status}`);
  }
}
