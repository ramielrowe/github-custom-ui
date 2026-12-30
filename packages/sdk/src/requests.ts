import {
  type QueryClient,
  type QueryKey,
  useInfiniteQuery,
  useMutation,
  useQuery,
} from "@tanstack/react-query";
import type { ActionName } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import { DataContext, SessionContext, useRequired } from "./context.ts";
import type { ApiError } from "./errors.ts";

// These types are the SDK's own, so that a new version of TanStack Query does not break plugins.

export interface Loaded<T> {
  /** Undefined until the first answer. It stays when a later request fails. */
  data: T | undefined;
  /** Why the latest request failed. */
  error: ApiError | null;
  isLoading: boolean;
  refetch: () => void;
}

export interface LoadedList<T> extends Loaded<T[]> {
  hasMore: boolean;
  /** Adds the next part of the list to `data`. */
  loadMore: () => void;
  isLoadingMore: boolean;
}

export type Result<T> = { ok: true; data: T } | { ok: false; error: ApiError };

export interface Action<Input, Output> {
  /** Never throws. Check `ok` in the result. */
  run: (input: Input) => Promise<Result<Output>>;
  isRunning: boolean;
  /** Why the latest attempt failed. */
  error: ApiError | null;
  /** The operator switched this action off, so the backend refuses it. */
  isSwitchedOff: boolean;
}

interface Request<T> {
  key: QueryKey;
  load: (api: ApiClient, signal: AbortSignal) => Promise<T>;
  /** For answers that can never change. */
  isFinal?: (data: T) => boolean;
}

export function useLoaded<T>({ key, load, isFinal }: Request<T>): Loaded<T> {
  const { api, queries } = useRequired(DataContext);
  const { data, error, isPending, refetch } = useQuery<T, ApiError>(
    {
      queryKey: key,
      queryFn: ({ signal }) => load(api, signal),
      ...(isFinal && {
        staleTime: ({ state }) => (state.data !== undefined && isFinal(state.data) ? "static" : 30_000),
      }),
    },
    queries,
  );
  return { data, error, isLoading: isPending, refetch: () => void refetch() };
}

interface Part<T> {
  items: T[];
  nextCursor: string | null;
}

interface ListRequest<T> {
  key: QueryKey;
  /** `next` holds the cursor, except for the first part. */
  load: (api: ApiClient, signal: AbortSignal, next: { cursor?: string }) => Promise<Part<T>>;
}

export function useLoadedList<T>({ key, load }: ListRequest<T>): LoadedList<T> {
  const { api, queries } = useRequired(DataContext);
  const list = useInfiniteQuery(
    {
      queryKey: key,
      queryFn: ({ signal, pageParam }) => load(api, signal, pageParam === null ? {} : { cursor: pageParam }),
      initialPageParam: null as string | null,
      getNextPageParam: (part: Part<T>) => part.nextCursor,
      select: ({ pages }) => pages.flatMap((part) => part.items),
    },
    queries,
  );
  return {
    data: list.data,
    error: list.error as ApiError | null,
    isLoading: list.isPending,
    refetch: () => void list.refetch(),
    hasMore: list.hasNextPage,
    loadMore: () => {
      if (!list.isFetching) void list.fetchNextPage();
    },
    isLoadingMore: list.isFetchingNextPage,
  };
}

export function useAction<Input, Output>(
  name: ActionName,
  send: (api: ApiClient, input: Input) => Promise<Output>,
  /** Asks again for what the action changed. After a failure too, because old data can be the cause. */
  refresh: (queries: QueryClient, input: Input) => Promise<unknown>,
): Action<Input, Output> {
  const { api, queries } = useRequired(DataContext);
  const { disabledActions } = useRequired(SessionContext);
  const mutation = useMutation<Output, ApiError, Input>(
    {
      mutationFn: (input) => send(api, input),
      onSettled: (_data, _error, input) => void refresh(queries, input),
    },
    queries,
  );
  return {
    run: (input) =>
      mutation.mutateAsync(input).then(
        (data) => ({ ok: true, data }),
        (error: ApiError) => ({ ok: false, error }),
      ),
    isRunning: mutation.isPending,
    error: mutation.error,
    isSwitchedOff: disabledActions.includes(name),
  };
}
