import { partialMatchKey, type QueryClient, type QueryKey } from "@tanstack/react-query";
import type { ChangeSignal, RepoRef } from "./api.generated.ts";

// GitHub ignores case in these names, so links with a different case share their data.
const fullName = (repo: RepoRef) => `${repo.owner}/${repo.name}`.toLowerCase();

/** Where each kind of data is kept. A key that starts with another key belongs to it. */
export const keys = {
  repos: ["repos"],
  repo: (repo: RepoRef) => ["repo", fullName(repo)],
  runs: (repo: RepoRef) => ["runs", fullName(repo)],
  run: (repo: RepoRef, runId: number) => ["run", fullName(repo), runId],
  log: (repo: RepoRef, jobId: number) => ["log", fullName(repo), jobId],
  workflows: (repo: RepoRef) => ["workflows", fullName(repo)],
  environments: (repo: RepoRef) => ["environments", fullName(repo)],
  deployments: (repo: RepoRef) => ["deployments", fullName(repo)],
  approvals: ["approvals"],
  approval: (id: string) => ["approval", id],
  github: ["github"],
} as const;

/** The start of the keys for what plugins load themselves. Changes on GitHub do not concern it. */
export const PLUGIN = "plugin";

function affected(change: ChangeSignal): QueryKey[] {
  switch (change.type) {
    case "run":
      return [keys.runs(change.repo), keys.run(change.repo, change.runId)];
    case "job":
      return [keys.run(change.repo, change.runId), keys.log(change.repo, change.jobId)];
    case "deployment":
      return [keys.deployments(change.repo), keys.environments(change.repo)];
    case "approval":
      return [keys.approvals, keys.approval(change.approvalId)];
    case "access":
    case "refresh":
      return [[]];
  }
}

/**
 * Asks again for the data that some changes affect, if a page is showing it. Each request is sent only once,
 * and requests that are already on their way start again unless `cancelRefetch` is false.
 */
export async function refresh(
  queries: QueryClient,
  changes: readonly ChangeSignal[],
  options?: { cancelRefetch: boolean },
): Promise<void> {
  const keys = changes.flatMap(affected);
  const predicate = ({ queryKey }: { queryKey: QueryKey }) =>
    queryKey[0] !== PLUGIN && keys.some((key) => partialMatchKey(queryKey, key));
  await queries.invalidateQueries({ predicate }, options);
}
