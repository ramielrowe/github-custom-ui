/**
 * Approvals. This part of the SDK is a preview: it can still change in any version, until both ways of
 * approving deployments work.
 */
import type {
  Environment as ApiEnvironment,
  Approval,
  ApprovalPolicy,
  operations,
  RepoRef,
  RequestApprovalBody,
} from "./api.generated.ts";
import type { Environment } from "./data.ts";
import { unwrap } from "./errors.ts";
import { keys, refresh } from "./keys.ts";
import { given, type Optional } from "./optional.ts";
import {
  type Action,
  type Loaded,
  type LoadedList,
  useAction,
  useLoaded,
  useLoadedList,
} from "./requests.ts";

export type {
  Approval,
  ApprovalDecision,
  ApprovalOutcome,
  ApprovalPolicy,
  ApprovalPullRequest,
  ApprovalRun,
  ApprovalState,
  ApprovalStyle,
  Verdict,
} from "./api.generated.ts";

type Query = NonNullable<operations["list_approvals"]["parameters"]["query"]>;
export type ApprovalFilters = Optional<Omit<Query, "cursor" | "repo"> & { repos: readonly RepoRef[] }>;

/** How deployments to an environment get approved. Null when they need no approval. */
export const approvalPolicy = (environment: Environment): ApprovalPolicy | null =>
  (environment as ApiEnvironment).approval;

/** Approvals across repos, newest first. */
export function useApprovals({ repos, ...filters }: ApprovalFilters = {}): LoadedList<Approval> {
  const repo = repos?.map(({ owner, name }) => `${owner}/${name}`);
  return useLoadedList({
    key: [...keys.approvals, { repo, ...filters }],
    load: async (api, signal, next) => {
      // Without any `repo`, the API would answer for all of them.
      if (repo?.length === 0) return { items: [], nextCursor: null };
      const query = { ...given({ ...filters, repo }), ...next };
      return unwrap(api.GET("/approvals", { params: { query }, signal }));
    },
  });
}

export function useApproval(id: string): Loaded<Approval> {
  return useLoaded({
    key: keys.approval(id),
    load: (api, signal) =>
      unwrap(api.GET("/approvals/{approvalId}", { params: { path: { approvalId: id } }, signal })),
  });
}

/** Asks for a deployment. */
export function useRequestApproval(): Action<{ repo: RepoRef } & RequestApprovalBody, Approval> {
  return useAction(
    "approval.request",
    (api, { repo: { owner, name }, ...body }) =>
      unwrap(api.POST("/repos/{owner}/{name}/approvals", { params: { path: { owner, name } }, body })),
    (queries) => queries.invalidateQueries({ queryKey: keys.approvals }),
  );
}

/** Pass the approval that the person was looking at. If it has moved on, the error is `conflict`. */
type Decision = { approval: Approval; comment?: string | undefined };

/** Approves a request, which starts the deployment. */
export function useApprove(): Action<Decision, Approval> {
  return useAction(
    "approval.approve",
    (api, { approval, comment = null }) =>
      unwrap(
        api.POST("/approvals/{approvalId}/approve", {
          params: { path: { approvalId: approval.id } },
          body: { sha: approval.sha, comment },
        }),
      ),
    (queries, { approval }) =>
      refresh(queries, [{ type: "approval", repo: approval.repo, approvalId: approval.id }]),
  );
}

export function useReject(): Action<Decision, Approval> {
  return useAction(
    "approval.reject",
    (api, { approval, comment = null }) =>
      unwrap(
        api.POST("/approvals/{approvalId}/reject", {
          params: { path: { approvalId: approval.id } },
          body: { sha: approval.sha, comment },
        }),
      ),
    (queries, { approval }) =>
      refresh(queries, [{ type: "approval", repo: approval.repo, approvalId: approval.id }]),
  );
}

/** Withdraws a request. */
export function useCancelApproval(): Action<Decision, Approval> {
  return useAction(
    "approval.cancel",
    (api, { approval, comment = null }) =>
      unwrap(
        api.POST("/approvals/{approvalId}/cancel", {
          params: { path: { approvalId: approval.id } },
          body: { comment },
        }),
      ),
    (queries, { approval }) =>
      refresh(queries, [{ type: "approval", repo: approval.repo, approvalId: approval.id }]),
  );
}
