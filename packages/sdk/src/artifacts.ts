import { useMemo } from "react";
import type { Artifact, ArtifactFiles, RepoRef } from "./api.generated.ts";
import { useArtifacts } from "./data.ts";
import { unwrap } from "./errors.ts";
import { keys } from "./keys.ts";
import { type Loaded, realError, useLoaded } from "./requests.ts";

// An artifact never changes. A new upload gets a new ID.
const isFinal = () => true;

/**
 * The files in an artifact. An artifact that was uploaded without a zip has one, with the artifact's name.
 * Nothing is loaded while the ID is undefined.
 */
export function useArtifactFiles(repo: RepoRef, artifactId: number | undefined): Loaded<ArtifactFiles> {
  const { owner, name } = repo;
  return useLoaded({
    key: [...keys.artifact(repo, artifactId), "files"],
    load: (api, signal) =>
      unwrap(
        api.GET("/repos/{owner}/{name}/artifacts/{artifactId}/files", {
          params: { path: { owner, name, artifactId: artifactId as number } },
          signal,
        }),
      ),
    isFinal,
    when: artifactId !== undefined,
  });
}

/**
 * One text file from an artifact, of at most 10 MB. For JSON, `useRunData` is easier. Nothing is loaded while
 * the ID is undefined.
 */
export function useArtifactFile(repo: RepoRef, artifactId: number | undefined, path: string): Loaded<string> {
  const { owner, name } = repo;
  return useLoaded({
    key: [...keys.artifact(repo, artifactId), "file", path],
    load: async (api, signal) => {
      const request = api.GET("/repos/{owner}/{name}/artifacts/{artifactId}/file", {
        params: { path: { owner, name, artifactId: artifactId as number }, query: { path } },
        parseAs: "text",
        signal,
      });
      // The client gives nothing for an empty file.
      return (await unwrap<string | undefined>(request)) ?? "";
    },
    isFinal,
    when: artifactId !== undefined,
  });
}

export interface RunDataOptions<T extends NonNullable<unknown>> {
  /** The artifact's name. */
  artifact: string;
  /** The path of a JSON file in the artifact, such as `details/7.json`. */
  file: string;
  /**
   * Checks the data and gives it its type. It has to throw when the data is not as expected, because anything
   * that ran in the workflow can have written it. It runs once for each file that arrives, so it must not
   * depend on anything else.
   */
  parse: (data: unknown) => T;
}

function read<T extends NonNullable<unknown>>(text: string, { file, parse }: RunDataOptions<T>): T {
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch (cause) {
    throw new Error(`The file ${file} is not valid JSON`, { cause });
  }
  const data = parse(json) as T | null | undefined;
  if (data === undefined || data === null) throw new Error("The plugin's `parse` returned nothing");
  return data;
}

/** GitHub does not promise an order, and a later artifact can have a lower ID. */
const newest = (artifacts: readonly Artifact[]) =>
  artifacts
    .filter(({ expired }) => !expired)
    .reduce<Artifact | undefined>(
      (best, each) => (best && (best.createdAt ?? "") >= (each.createdAt ?? "") ? best : each),
      undefined,
    );

/**
 * Data that a run uploaded as JSON in an artifact. Null when the run has no such artifact, or not yet, or when
 * GitHub deleted it. It appears by itself when the job that uploads it ends. A file that is missing from the
 * artifact is an error.
 */
export function useRunData<T extends NonNullable<unknown>>(
  repo: RepoRef,
  runId: number,
  options: RunDataOptions<T>,
): Loaded<T | null, Error> {
  const list = useArtifacts(repo, runId, { name: options.artifact });
  const artifact = list.data && newest(list.data);
  const file = useArtifactFile(repo, artifact?.id, options.file);
  const text = file.data;

  // biome-ignore lint/correctness/useExhaustiveDependencies: callers write `parse` inline, so it is new each time.
  const result = useMemo(() => {
    if (text === undefined) return undefined;
    try {
      return { data: read(text, options), error: null };
    } catch (error) {
      return { data: undefined, error: realError(error) };
    }
  }, [text, options.file]);

  return {
    data: list.data && !artifact ? null : result?.data,
    error: list.error ?? file.error ?? result?.error ?? null,
    isLoading: list.isLoading || file.isLoading,
    refetch: () => {
      list.refetch();
      if (file.error) file.refetch();
    },
  };
}
