import { randomUUID } from "node:crypto";
import type { RunClaims } from "./oidc.ts";

export const DEPLOY_WORKFLOW = "gate-deploy.yml";
/** The environment written in the deploy workflow. */
export const DEPLOY_ENVIRONMENT = "test-production";

export interface EnvironmentRules {
  approvers: string[];
  allowSelfApproval: boolean;
  /** False only in the private test repo, where GitHub Free has no environments. */
  githubEnvironment: boolean;
}

export interface Approval {
  id: string;
  repo: string;
  environment: string;
  sha: string;
  requestedBy: string;
  approvedBy?: string;
  status: "requested" | "starting" | "approved" | "used" | "failed";
  /** Copied when approved, so later rule changes do not alter this approval. */
  needsGithubEnvironment: boolean;
  runId?: number;
}

export type Decision =
  | { outcome: "allow"; approval: Approval }
  | { outcome: "retry"; reason: string }
  | { outcome: "deny"; reason: string };

export function parseRules(text: string, environment: string): EnvironmentRules {
  const file = JSON.parse(text) as { environments?: Record<string, Partial<EnvironmentRules>> };
  const environments = file.environments ?? {};
  const rules = Object.hasOwn(environments, environment) ? environments[environment] : undefined;
  if (!rules) throw new Error(`The rules file has no environment called ${environment}`);
  if (!Array.isArray(rules.approvers) || rules.approvers.length === 0) {
    throw new Error(`The rules file lists no approver teams for ${environment}`);
  }
  return {
    approvers: rules.approvers.map(String),
    allowSelfApproval: rules.allowSelfApproval === true,
    githubEnvironment: rules.githubEnvironment !== false,
  };
}

/** Kept in memory on purpose. After a restart every old approval is gone, so its deploy stops. */
export class ApprovalStore {
  readonly #items = new Map<string, Approval>();

  all(): Approval[] {
    return [...this.#items.values()].reverse();
  }

  get(id: string): Approval | undefined {
    return this.#items.get(id);
  }

  byRun(repo: string, runId: number): Approval | undefined {
    return this.all().find((item) => item.repo === repo && item.runId === runId);
  }

  request(input: Pick<Approval, "repo" | "environment" | "sha" | "requestedBy">): Approval {
    const approval: Approval = { ...input, id: randomUUID(), status: "requested", needsGithubEnvironment: true };
    this.#items.set(approval.id, approval);
    return approval;
  }

  /** Decides whether a deploy job may continue. Anything unexpected is a no. */
  decide(claims: RunClaims, repos: readonly string[]): Decision {
    const deny = (reason: string): Decision => ({ outcome: "deny", reason });
    if (!repos.includes(claims.repository)) return deny("this repo is not part of the test");
    if (claims.ref !== "refs/heads/main") return deny("the run is not on the main branch");
    if (claims.workflow_ref !== `${claims.repository}/.github/workflows/${DEPLOY_WORKFLOW}@refs/heads/main`) {
      return deny("this is not the deploy workflow on main");
    }
    if (claims.event_name !== "workflow_dispatch") return deny("the run was not started by a dispatch");
    if (claims.run_attempt !== "1") return deny("a re-run needs a new approval");

    const approval = this.byRun(claims.repository, Number(claims.run_id));
    if (!approval) {
      // GitHub can start the job before its answer with the run ID reaches us.
      const starting = this.all().some((item) => item.repo === claims.repository && item.status === "starting");
      return starting
        ? { outcome: "retry", reason: "an approval is still being recorded" }
        : deny("no approval exists for this run");
    }
    if (approval.status !== "approved") return deny("this approval was already used");
    if (approval.needsGithubEnvironment && claims.environment !== approval.environment) {
      return deny("the job is not using the approved environment");
    }
    approval.status = "used";
    return { outcome: "allow", approval };
  }
}
