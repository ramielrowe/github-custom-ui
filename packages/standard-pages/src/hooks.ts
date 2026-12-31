import { type ApiError, type LoadedList, type RepoRef, useRepo } from "@github-custom-ui/sdk";
import { useEffect, useEffectEvent } from "react";

/** Loads every part of a list. Only for lists that stay short, because each part is a request to GitHub. */
export function useAll<T>(list: LoadedList<T>): LoadedList<T> {
  const next = useEffectEvent(list.loadMore);
  const more = list.hasMore && !list.isLoadingMore && !list.error;
  // `data` is here because a quick answer can arrive without `more` ever being seen as false.
  // biome-ignore lint/correctness/useExhaustiveDependencies: see above
  useEffect(() => {
    if (more) next();
  }, [more, list.data]);
  return list;
}

/** Whether this person can start, re-run and cancel runs. False until it is known. */
export function useCanWrite(repo: RepoRef): { canWrite: boolean; error: ApiError | null } {
  const { data, error } = useRepo(repo);
  const canWrite =
    data !== undefined && !data.archived && ["write", "maintain", "admin"].includes(data.access);
  return { canWrite, error };
}
