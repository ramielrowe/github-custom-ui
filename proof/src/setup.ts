import { randomBytes } from "node:crypto";
import sodium from "libsodium-wrappers";
import { DEPLOY_ENVIRONMENT } from "./approvals.ts";
import type { GitHub } from "./github.ts";
import { UserError } from "./proof.ts";

export const TEAM = "test-approvers";
const SECRET = "DUMMY_SECRET";
const VARIABLE = "BACKEND_URL";

export interface Target {
  org: string;
  repo: string;
  publicUrl: string;
}

export interface Step {
  name: string;
  ok: boolean;
  detail: string;
}

/** Opens GitHub's token form with everything filled in except the repo. */
export function tokenUrl({ org, repo }: Target): string {
  const query = new URLSearchParams({
    name: "Live test setup",
    description: `One-time setup of ${org}/${repo}. Delete it afterwards.`,
    target_name: org,
    expires_in: "1",
    administration: "write",
    environments: "write",
    actions_variables: "write",
    members: "write",
  });
  return `https://github.com/settings/personal-access-tokens/new?${query}`;
}

/** The form that GitHub uses to register the app under test, with only the access that the design needs. */
export function appManifest({ org, repo, publicUrl }: Target, pageUrl: string) {
  return {
    name: `gate-test-${randomBytes(4).toString("hex")}`,
    url: `https://github.com/${org}/${repo}`,
    hook_attributes: { url: `${publicUrl}/webhooks/github`, active: true },
    redirect_url: `${pageUrl}/app/created`,
    callback_urls: [`${pageUrl}/auth/callback`],
    setup_url: `${pageUrl}/`,
    public: false,
    default_permissions: {
      actions: "write",
      checks: "read",
      contents: "read",
      deployments: "read",
      members: "read",
    },
    default_events: ["workflow_run", "workflow_job", "deployment", "deployment_status"],
  };
}

async function seal(value: string, publicKey: string): Promise<string> {
  await sodium.ready;
  const key = sodium.from_base64(publicKey, sodium.base64_variants.ORIGINAL);
  return sodium.to_base64(sodium.crypto_box_seal(value, key), sodium.base64_variants.ORIGINAL);
}

/** Prepares the test repo with the person's own token. Every step can be repeated safely. */
export async function setUpRepo(github: GitHub, token: string, login: string, target: Target): Promise<Step[]> {
  const { org, publicUrl } = target;
  const repo = `/repos/${org}/${target.repo}`;
  const team = `/orgs/${org}/teams/${TEAM}`;
  const environment = `${repo}/environments/${DEPLOY_ENVIRONMENT}`;

  const owner = await github.json<{ login: string }>(token, "GET", "/user");
  if (owner.login !== login) throw new UserError(`That token belongs to ${owner.login}, but you signed in as ${login}`);

  const steps: [string, () => Promise<string>][] = [
    [
      `Team ${TEAM}, with you in it and write access to the repo`,
      async () => {
        if (!(await github.find(token, team))) {
          await github.json(token, "POST", `/orgs/${org}/teams`, { name: TEAM, privacy: "closed" });
        }
        await github.json(token, "PUT", `${team}/memberships/${encodeURIComponent(login)}`, { role: "maintainer" });
        await github.json(token, "PUT", `${team}${repo}`, { permission: "push" });
        return "ready";
      },
    ],
    [
      `Environment ${DEPLOY_ENVIRONMENT}, limited to main`,
      async () => {
        const policies = `${environment}/deployment-branch-policies`;
        await github.json(token, "PUT", environment, {
          deployment_branch_policy: { protected_branches: false, custom_branch_policies: true },
        });
        const list = () => github.json<{ branch_policies: { name: string }[] }>(token, "GET", policies);
        if (!(await list()).branch_policies.some((item) => item.name === "main")) {
          await github.json(token, "POST", policies, { name: "main", type: "branch" });
        }
        const others = (await list()).branch_policies.filter((item) => item.name !== "main").map((item) => item.name);
        if (others.length) throw new Error(`it also accepts ${others.join(", ")}. Remove that in the repo settings`);
        return "ready";
      },
    ],
    [
      `Environment secret ${SECRET}, with a random value`,
      async () => {
        const secrets = `${environment}/secrets`;
        const { key, key_id } = await github.json<{ key: string; key_id: string }>(token, "GET", `${secrets}/public-key`);
        const encrypted_value = await seal(randomBytes(16).toString("hex"), key);
        await github.json(token, "PUT", `${secrets}/${SECRET}`, { encrypted_value, key_id });
        return "ready";
      },
    ],
    [
      `Repository variable ${VARIABLE}`,
      async () => {
        const variables = `${repo}/actions/variables`;
        const body = { name: VARIABLE, value: publicUrl };
        if (await github.find(token, `${variables}/${VARIABLE}`)) {
          await github.json(token, "PATCH", `${variables}/${VARIABLE}`, body);
        } else {
          await github.json(token, "POST", variables, body);
        }
        return publicUrl;
      },
    ],
    [
      "Rule that changes to main need a pull request",
      async () => {
        const rules = await github.json<{ type: string }[]>(token, "GET", `${repo}/rules/branches/main`);
        if (rules.some((rule) => rule.type === "pull_request")) return "ready";
        await github.json(token, "POST", `${repo}/rulesets`, {
          name: "Changes to main need a pull request",
          target: "branch",
          enforcement: "active",
          conditions: { ref_name: { include: ["refs/heads/main"], exclude: [] } },
          rules: [
            {
              type: "pull_request",
              parameters: {
                required_approving_review_count: 0,
                dismiss_stale_reviews_on_push: false,
                require_code_owner_review: false,
                require_last_push_approval: false,
                required_review_thread_resolution: false,
              },
            },
          ],
        });
        return "ready";
      },
    ],
  ];

  const results: Step[] = [];
  for (const [name, run] of steps) {
    try {
      results.push({ name, ok: true, detail: await run() });
    } catch (error) {
      results.push({ name, ok: false, detail: (error as Error).message });
    }
  }
  return results;
}
