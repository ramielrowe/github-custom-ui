import type {
  Environment as ApiEnvironment,
  Artifact,
  Deployment,
  Dispatched,
  GitHubData,
  Job,
  JobLog,
  operations,
  Repo,
  RepoRef,
  RerunBody,
  Run,
  Workflow,
  WorkflowForm,
} from "./api.generated.ts";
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

type Filters<Name extends keyof operations> = Optional<
  Omit<NonNullable<operations[Name]["parameters"]["query"]>, "cursor">
>;

export type RepoFilters = Filters<"list_repos">;
export type RunFilters = Filters<"list_runs">;
export type ArtifactFilters = Filters<"list_artifacts">;
export type DeploymentFilters = Filters<"list_deployments">;

/** An environment. How its deployments get approved is in the preview part of the SDK. */
export type Environment = Omit<ApiEnvironment, "approval">;

/** The path parameters of a repo. Callers can pass a `Repo`, which has more in it. */
const at = ({ owner, name }: RepoRef) => ({ owner, name });

/** The repos that this person can see and the app is installed on. */
export function useRepos(filters: RepoFilters = {}): LoadedList<Repo> {
  return useLoadedList({
    key: [...keys.repos, filters],
    load: (api, signal, next) =>
      unwrap(api.GET("/repos", { params: { query: { ...given(filters), ...next } }, signal })),
  });
}

export function useRepo(repo: RepoRef): Loaded<Repo> {
  return useLoaded({
    key: keys.repo(repo),
    load: (api, signal) => unwrap(api.GET("/repos/{owner}/{name}", { params: { path: at(repo) }, signal })),
  });
}

/** The runs in a repo, newest first. */
export function useRuns(repo: RepoRef, filters: RunFilters = {}): LoadedList<Run> {
  return useLoadedList({
    key: [...keys.runs(repo), filters],
    load: (api, signal, next) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/runs", {
          params: { path: at(repo), query: { ...given(filters), ...next } },
          signal,
        }),
      ),
  });
}

/** One attempt of a run. Without `attempt`, the latest one. */
export function useRun(
  repo: RepoRef,
  runId: number,
  { attempt }: Optional<{ attempt: number }> = {},
): Loaded<Run> {
  return useLoaded({
    key: [...keys.run(repo, runId), "attempt", attempt ?? "latest"],
    load: (api, signal) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/runs/{runId}", {
          params: { path: { ...at(repo), runId }, query: given({ attempt }) },
          signal,
        }),
      ),
  });
}

/** The jobs of one attempt of a run, with their steps. Without `attempt`, the latest one. */
export function useJobs(
  repo: RepoRef,
  runId: number,
  { attempt }: Optional<{ attempt: number }> = {},
): LoadedList<Job> {
  return useLoadedList({
    key: [...keys.run(repo, runId), "jobs", attempt ?? "latest"],
    load: (api, signal, next) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/runs/{runId}/jobs", {
          params: {
            path: { ...at(repo), runId },
            query: { ...given({ attempt }), ...next },
          },
          signal,
        }),
      ),
  });
}

/** The log of a job. GitHub gives it out only after the job ends. */
export function useJobLog(repo: RepoRef, jobId: number): Loaded<JobLog> {
  return useLoaded({
    key: keys.log(repo, jobId),
    load: (api, signal) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/jobs/{jobId}/log", {
          params: { path: { ...at(repo), jobId } },
          signal,
        }),
      ),
    isFinal: (log) => log.status === "available",
  });
}

/**
 * The artifacts of a run, newest first. They belong to the whole run, not to one attempt. Running all jobs
 * again deletes the earlier ones.
 */
export function useArtifacts(
  repo: RepoRef,
  runId: number,
  filters: ArtifactFilters = {},
): LoadedList<Artifact> {
  return useLoadedList({
    key: [...keys.run(repo, runId), "artifacts", filters],
    load: (api, signal, next) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/runs/{runId}/artifacts", {
          params: { path: { ...at(repo), runId }, query: { ...given(filters), ...next } },
          signal,
        }),
      ),
  });
}

export function useWorkflows(repo: RepoRef): LoadedList<Workflow> {
  return useLoadedList({
    key: keys.workflows(repo),
    load: (api, signal, next) =>
      unwrap(api.GET("/repos/{owner}/{name}/workflows", { params: { path: at(repo), query: next }, signal })),
  });
}

/** What a form that starts a workflow needs. `ref` is a branch or tag, or the default branch without it. */
export function useWorkflowForm(
  repo: RepoRef,
  workflowId: number,
  { ref }: Optional<{ ref: string }> = {},
): Loaded<WorkflowForm> {
  return useLoaded({
    key: [...keys.workflows(repo), workflowId, "form", ref ?? null],
    load: (api, signal) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/workflows/{workflowId}/form", {
          params: { path: { ...at(repo), workflowId }, query: given({ ref }) },
          signal,
        }),
      ),
  });
}

export function useEnvironments(repo: RepoRef): LoadedList<Environment> {
  return useLoadedList({
    key: keys.environments(repo),
    load: (api, signal, next) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/environments", { params: { path: at(repo), query: next }, signal }),
      ),
  });
}

/** The deployments of a repo, newest first. */
export function useDeployments(repo: RepoRef, filters: DeploymentFilters = {}): LoadedList<Deployment> {
  return useLoadedList({
    key: [...keys.deployments(repo), filters],
    load: (api, signal, next) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/deployments", {
          params: { path: at(repo), query: { ...given(filters), ...next } },
          signal,
        }),
      ),
  });
}

/**
 * Reads something from GitHub that the other hooks do not cover, such as
 * `/repos/acme/web/releases?per_page=5`. The backend allows only a list of paths.
 */
export function useGitHub(path: string): Loaded<GitHubData> {
  return useLoaded({
    key: [...keys.github, path],
    load: (api, signal) => unwrap(api.GET("/github", { params: { query: { path } }, signal })),
  });
}

type WorkflowTarget = { repo: RepoRef; workflowId: number };
type RunTarget = { repo: RepoRef; runId: number };
type StartWorkflow = WorkflowTarget & {
  /** A branch or tag. */
  ref: string;
  inputs?: Record<string, string | number | boolean> | undefined;
};

/** Starts a workflow, and returns the ID of the new run. */
export function useStartWorkflow(): Action<StartWorkflow, Dispatched> {
  return useAction(
    "workflow.dispatch",
    (api, { repo, workflowId, ref, inputs = {} }) =>
      unwrap(
        api.POST("/repos/{owner}/{name}/workflows/{workflowId}/dispatch", {
          params: { path: { ...at(repo), workflowId } },
          body: { ref, inputs },
        }),
      ),
    (queries, { repo }) => queries.invalidateQueries({ queryKey: keys.runs(repo) }),
  );
}

export function useEnableWorkflow(): Action<WorkflowTarget, void> {
  return useAction(
    "workflow.enable",
    (api, { repo, workflowId }) =>
      unwrap<void>(
        api.POST("/repos/{owner}/{name}/workflows/{workflowId}/enable", {
          params: { path: { ...at(repo), workflowId } },
        }),
      ),
    (queries, { repo }) => queries.invalidateQueries({ queryKey: keys.workflows(repo) }),
  );
}

export function useDisableWorkflow(): Action<WorkflowTarget, void> {
  return useAction(
    "workflow.disable",
    (api, { repo, workflowId }) =>
      unwrap<void>(
        api.POST("/repos/{owner}/{name}/workflows/{workflowId}/disable", {
          params: { path: { ...at(repo), workflowId } },
        }),
      ),
    (queries, { repo }) => queries.invalidateQueries({ queryKey: keys.workflows(repo) }),
  );
}

/** Runs a finished run again: all its jobs, the failed ones, or one job. */
export function useRerun(): Action<RunTarget & RerunBody, void> {
  return useAction(
    "run.rerun",
    (api, { repo, runId, ...body }) =>
      unwrap<void>(
        api.POST("/repos/{owner}/{name}/runs/{runId}/rerun", {
          params: { path: { ...at(repo), runId } },
          body,
        }),
      ),
    (queries, { repo, runId }) => refresh(queries, [{ type: "run", repo, runId }]),
  );
}

/** Cancels a run. `force` stops a run that ignores a normal cancel. */
export function useCancelRun(): Action<RunTarget & { force?: boolean | undefined }, void> {
  return useAction(
    "run.cancel",
    (api, { repo, runId, force = false }) =>
      unwrap<void>(
        api.POST("/repos/{owner}/{name}/runs/{runId}/cancel", {
          params: { path: { ...at(repo), runId } },
          body: { force },
        }),
      ),
    (queries, { repo, runId }) => refresh(queries, [{ type: "run", repo, runId }]),
  );
}
