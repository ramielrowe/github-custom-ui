import { useMemo } from "react";
import type { ArtifactFiles, RepoRef } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import { useArtifacts } from "./data.ts";
import { unwrap } from "./errors.ts";
import { keys } from "./keys.ts";
import { type Loaded, useLoaded } from "./requests.ts";

// An artifact never changes. A new upload gets a new ID.
const isFinal = () => true;

function readFile(api: ApiClient, signal: AbortSignal, repo: RepoRef, artifactId: number, path: string) {
  const { owner, name } = repo;
  const request = api.GET("/repos/{owner}/{name}/artifacts/{artifactId}/file", {
    params: { path: { owner, name, artifactId }, query: { path } },
    parseAs: "text",
    signal,
  });
  // The client gives nothing for an empty file.
  return unwrap<string | undefined>(request).then((text) => text ?? "");
}

/** The files in an artifact. An artifact that was uploaded without a zip has one, with the artifact's name. */
export function useArtifactFiles(repo: RepoRef, artifactId: number): Loaded<ArtifactFiles> {
  const { owner, name } = repo;
  return useLoaded({
    key: [...keys.artifact(repo, artifactId), "files"],
    load: (api, signal) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/artifacts/{artifactId}/files", {
          params: { path: { owner, name, artifactId } },
          signal,
        }),
      ),
    isFinal,
  });
}

/** One text file from an artifact, of at most 10 MB. For JSON, `useRunData` is easier. */
export function useArtifactFile(repo: RepoRef, artifactId: number, path: string): Loaded<string> {
  return useLoaded({
    key: [...keys.artifact(repo, artifactId), "text", path],
    load: (api, signal) => readFile(api, signal, repo, artifactId, path),
    isFinal,
  });
}

export interface RunDataOptions<T> {
  /** The artifact's name. */
  artifact: string;
  /** The path of a JSON file in the artifact, such as `details/7.json`. */
  file: string;
  /**
   * Checks the data and gives it its type. It has to throw when the data is not as expected, because anything
   * that ran in the workflow can have written it. It gets nothing else to work with: it runs once for each
   * file that arrives, and not again when it changes.
   */
  parse: (data: unknown) => T;
}

/**
 * Data that a run uploaded as JSON in an artifact. Null when the run has no such artifact, or not yet. It
 * appears by itself when the job that uploads it ends.
 */
export function useRunData<T>(
  repo: RepoRef,
  runId: number,
  { artifact, file, parse }: RunDataOptions<T>,
): Loaded<T | null, Error> {
  const found = useArtifacts(repo, runId, { name: artifact });
  const id = found.data?.[0]?.id;
  const json = useLoaded<{ value: unknown }, Error>({
    key: [...keys.artifact(repo, id ?? 0), "json", file],
    load: async (api, signal) => {
      const text = await readFile(api, signal, repo, id ?? 0, file);
      try {
        return { value: JSON.parse(text) as unknown };
      } catch (cause) {
        throw new Error(`The file ${file} is not valid JSON`, { cause });
      }
    },
    isFinal,
    when: id !== undefined,
  });

  const loaded = json.data;
  // biome-ignore lint/correctness/useExhaustiveDependencies: callers write `parse` inline, so it is new each time.
  const parsed = useMemo(() => {
    if (!loaded) return undefined;
    try {
      return { data: parse(loaded.value), error: null };
    } catch (error) {
      return { data: undefined, error: error instanceof Error ? error : new Error(String(error)) };
    }
  }, [loaded]);

  return {
    data: found.data?.length === 0 ? null : parsed?.data,
    error: found.error ?? json.error ?? parsed?.error ?? null,
    isLoading: found.isLoading || json.isLoading,
    refetch: () => {
      found.refetch();
      if (json.error) json.refetch();
    },
  };
}
