import { type ApiError, type LoadedList, type RepoRef, useRepo } from "@github-custom-ui/sdk";
import { useEffect, useEffectEvent, useState } from "react";

/** Calls `action` again and again while `active` is true and the person can see the page. */
export function useRepeat(active: boolean, milliseconds: number, action: () => void): void {
  const act = useEffectEvent(() => {
    if (document.visibilityState === "visible") action();
  });
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(act, milliseconds);
    return () => clearInterval(timer);
  }, [active, milliseconds]);
}

/** The time, which moves on while `active` is true. */
export function useNow(active: boolean, milliseconds: number): number {
  const [now, setNow] = useState(Date.now);
  useRepeat(active, milliseconds, () => setNow(Date.now()));
  return now;
}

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
