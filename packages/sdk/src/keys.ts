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
  artifact: (repo: RepoRef, artifactId: number | undefined) => ["artifact", fullName(repo), artifactId],
  liveData: (repo: RepoRef, runId: number) => ["live-data", fullName(repo), runId],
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
      // GitHub reports only for the job when a run starts to wait for an approval, or goes on after it.
      return [
        keys.runs(change.repo),
        keys.run(change.repo, change.runId),
        keys.log(change.repo, change.jobId),
      ];
    case "live_data":
      return [keys.liveData(change.repo, change.runId)];
    case "deployment":
      return [keys.deployments(change.repo), keys.environments(change.repo)];
    case "approval":
      return [
        keys.approvals,
        keys.approval(change.approvalId),
        // They show the commit that was approved, once the deploy job has asked for it.
        keys.deployments(change.repo),
        keys.environments(change.repo),
      ];
    case "access":
    case "refresh":
      return [[]];
  }
}

/** Finds the data that some changes affect. */
export function affects(changes: readonly ChangeSignal[]) {
  const keys = changes.flatMap(affected);
  return ({ queryKey }: { queryKey: QueryKey }) =>
    queryKey[0] !== PLUGIN && keys.some((key) => partialMatchKey(queryKey, key));
}

/** Asks again for the data that some changes affect, if a page is showing it. Each request is sent only once. */
export async function refresh(queries: QueryClient, changes: readonly ChangeSignal[]): Promise<void> {
  const predicate = affects(changes);
  // Starting these again would lose what the person asked for, but their answers can be from before the change.
  const unfinished = queries
    .getQueryCache()
    .findAll({ predicate, fetchStatus: "fetching" })
    .filter(({ state }) => state.data === undefined || state.fetchMeta?.fetchMore);
  await Promise.all([
    queries.invalidateQueries({ predicate: (query) => predicate(query) && !unfinished.includes(query) }),
    ...unfinished.map(async (query) => {
      await query.promise?.catch(() => {});
      await queries.invalidateQueries({ queryKey: query.queryKey, exact: true });
    }),
  ]);
}
