import { type LoadedList, type RepoRef, useRepo } from "@github-custom-ui/sdk";
import { useEffect, useEffectEvent, useState } from "react";

/** Calls `action` again and again while `active` is true. */
export function useRepeat(active: boolean, milliseconds: number, action: () => void): void {
  const act = useEffectEvent(action);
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
  // `data` is here because `loadMore` does nothing while the list is being loaded again.
  // biome-ignore lint/correctness/useExhaustiveDependencies: see above
  useEffect(() => {
    if (more) next();
  }, [more, list.data]);
  return list;
}

/** Whether this person can start, re-run and cancel runs. False until it is known. */
export function useCanWrite(repo: RepoRef): boolean {
  const { data } = useRepo(repo);
  return data !== undefined && !data.archived && ["write", "maintain", "admin"].includes(data.access);
}
