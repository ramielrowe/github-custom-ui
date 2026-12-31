import { useMemo } from "react";
import type { Run } from "./api.generated.ts";
import { unwrap } from "./errors.ts";
import { keys } from "./keys.ts";
import { type Loaded, realError, useLoaded } from "./requests.ts";

export interface LiveDataOptions<T> {
  /** The name under which the jobs publish. */
  name: string;
  /**
   * Checks a value and gives it its type. It has to throw when the value is not as expected, because any script
   * in the job can have written it. It must not depend on props or state.
   */
  parse: (data: unknown) => T;
}

export interface LiveValue<T> {
  /** The job that published it. It is the `id` of a `Job`. */
  jobId: number;
  value: T;
  updatedAt: string;
}

/**
 * What the jobs of a run publish with the command `live-data` while they run. It updates by itself. There is one
 * value for each job that published something under this name, and only for the attempt of `run`. Use it only to
 * show something, because any script in a job can publish anything, and the values are lost after a day or
 * earlier. When the check of some values fails, `error` says why and `data` has the others.
 */
export function useLiveData<T>(
  run: Pick<Run, "repo" | "id" | "attempt">,
  { name, parse }: LiveDataOptions<T>,
): Loaded<LiveValue<T>[], Error> {
  const { repo, id: runId, attempt } = run;
  const loaded = useLoaded({
    key: [...keys.liveData(repo, runId), attempt, name],
    load: async (api, signal) => {
      const request = api.GET("/repos/{owner}/{name}/runs/{runId}/live-data", {
        params: { path: { owner: repo.owner, name: repo.name, runId }, query: { attempt, name } },
        signal,
      });
      return (await unwrap(request)).items;
    },
  });

  // biome-ignore lint/correctness/useExhaustiveDependencies: callers write `parse` inline, so it is new each time.
  const result = useMemo(() => {
    let error: Error | null = null;
    const data = loaded.data?.flatMap(({ jobId, value, updatedAt }) => {
      try {
        return [{ jobId, value: parse(value), updatedAt }];
      } catch (cause) {
        error ??= realError(cause);
        return [];
      }
    });
    return { data, error };
  }, [loaded.data]);

  return { ...loaded, data: result.data, error: loaded.error ?? result.error };
}
