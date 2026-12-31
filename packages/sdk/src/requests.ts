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
import { ApiError } from "./errors.ts";
import { PLUGIN } from "./keys.ts";

// These types and options are the SDK's own, so that a new version of TanStack Query does not break plugins.

export interface Loaded<T, Failure extends Error = ApiError> {
  /** Undefined until the first answer. It stays when a later request fails. */
  data: T | undefined;
  /** Why the latest request failed. */
  error: Failure | null;
  isLoading: boolean;
  /** Loads it again, or waits for a request that is already on its way. */
  refetch: () => void;
}

export interface LoadedList<T> extends Loaded<T[]> {
  hasMore: boolean;
  /** Adds the next part of the list to `data`. */
  loadMore: () => void;
  isLoadingMore: boolean;
}

export type Result<T, Failure extends Error = ApiError> =
  { ok: true; data: T } | { ok: false; error: Failure };

export interface Change<Input, Output, Failure extends Error = Error> {
  /** Never throws. Check `ok` in the result. */
  run: (input: Input) => Promise<Result<Output, Failure>>;
  isRunning: boolean;
  /** Why the latest attempt failed. */
  error: Failure | null;
}

/** A change on GitHub, through the backend. */
export interface Action<Input, Output> extends Change<Input, Output, ApiError> {
  /** The operator switched this action off, so the backend refuses it. */
  isSwitchedOff: boolean;
}

interface Request<T> {
  key: QueryKey;
  load: (api: ApiClient, signal: AbortSignal) => Promise<T>;
  /** For answers that can never change. */
  isFinal?: (data: T) => boolean;
  /** False while something that `load` needs is still missing. */
  when?: boolean;
}

/** Something that never changes fails in the same way each time. */
const isFinalError = (error: unknown) =>
  error instanceof ApiError && ["invalid_request", "not_found", "too_large"].includes(error.code);

/** Repeated calls would otherwise cancel each other, and a slow answer would never arrive. */
const JOIN = { cancelRefetch: false };

export function useLoaded<T, Failure extends Error = ApiError>({
  key,
  load,
  isFinal,
  when = true,
}: Request<T>): Loaded<T, Failure> {
  const { api, queries } = useRequired(DataContext);
  const { data, error, isPending, refetch } = useQuery<T, Failure>(
    {
      queryKey: key,
      queryFn: ({ signal }) => load(api, signal),
      enabled: when,
      ...(isFinal && {
        staleTime: ({ state }) => (state.data !== undefined && isFinal(state.data) ? "static" : 30_000),
        refetchOnWindowFocus: ({ state }) => !isFinalError(state.error),
      }),
    },
    queries,
  );
  const again = () => {
    if (when) void refetch(JOIN);
  };
  return { data, error, isLoading: isPending && when, refetch: again };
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
    refetch: () => void list.refetch(JOIN),
    hasMore: list.hasNextPage,
    loadMore: async () => {
      const query = queries.getQueryCache().find({ queryKey: key, exact: true });
      if (query?.state.fetchStatus === "fetching") {
        // The next part would cancel an update of the list, so it comes after it.
        await query.promise?.catch(() => {});
        if (!query.isActive()) return;
      }
      await list.fetchNextPage({ cancelRefetch: false });
    },
    isLoadingMore: list.isFetchingNextPage,
  };
}

function useSend<Input, Output, Failure extends Error>(
  send: (input: Input) => Promise<Output>,
  refresh: (input: Input) => Promise<unknown>,
): Change<Input, Output, Failure> {
  const { queries } = useRequired(DataContext);
  const mutation = useMutation<Output, Failure, Input>(
    {
      // Without what TanStack Query passes after the input.
      mutationFn: (input) => send(input),
      // After a failure too, because old data can be the cause.
      onSettled: (_data, _error, input) => void refresh(input),
    },
    queries,
  );
  return {
    run: (input) =>
      mutation.mutateAsync(input).then(
        (data) => ({ ok: true, data }),
        (error: Failure) => ({ ok: false, error }),
      ),
    isRunning: mutation.isPending,
    error: mutation.error,
  };
}

export function useAction<Input, Output>(
  name: ActionName,
  send: (api: ApiClient, input: Input) => Promise<Output>,
  /** Asks again for what the action changed. */
  refresh: (queries: QueryClient, input: Input) => Promise<unknown>,
): Action<Input, Output> {
  const { api, queries } = useRequired(DataContext);
  const { disabledActions } = useRequired(SessionContext);
  const change = useSend<Input, Output, ApiError>(
    (input) => send(api, input),
    (input) => refresh(queries, input),
  );
  return { ...change, isSwitchedOff: disabledActions.includes(name) };
}

/**
 * Plain data, because two keys are the same when their JSON is. TypeScript refuses an object whose type is an
 * `interface`, so spread it: `{ ...mine }`.
 */
export type KeyPart =
  string | number | boolean | null | undefined | readonly KeyPart[] | { readonly [name: string]: KeyPart };

/** Names some data. Start it with the plugin's id, because all plugins share one store. */
export type DataKey = readonly [plugin: string, ...parts: KeyPart[]];

/** Plugins and their libraries can throw anything, but pages show the message of an `Error`. */
export function realError(error: unknown): Error {
  if (error instanceof Error) return error;
  const message = typeof error === "string" ? error : (error as { message?: unknown } | null)?.message;
  return new Error(typeof message === "string" ? message : "Something went wrong", { cause: error });
}

async function withRealErrors<T>(run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (error) {
    throw realError(error);
  }
}

// Apart from the SDK's own data, whatever a plugin calls itself.
const ownKey = (key: DataKey): QueryKey => [PLUGIN, ...key];

export interface LoadOptions<T> {
  /** Has to contain everything that `load` depends on. Components with the same key share one request. */
  key: DataKey;
  /**
   * Has to throw when it fails. `fetch` does not do that for answers such as 404. Gives null when there is
   * nothing.
   */
  load: (signal: AbortSignal) => Promise<T>;
  /** False while something that `load` needs is still missing. */
  when?: boolean | undefined;
  /** Loads again after this many milliseconds, while the page is visible. */
  refetchEvery?: number | undefined;
}

/** Loads a plugin's own data, such as from another service. It is forgotten when the person signs out. */
export function useLoad<T extends NonNullable<unknown> | null>({
  key,
  load,
  when = true,
  refetchEvery,
}: LoadOptions<T>): Loaded<T, Error> {
  const { queries } = useRequired(DataContext);
  const { data, error, isPending, refetch } = useQuery<T>(
    {
      queryKey: ownKey(key),
      queryFn: ({ signal }) =>
        withRealErrors(async () => {
          const loaded = await load(signal);
          if (loaded === undefined) throw new Error("The plugin loaded nothing");
          return loaded;
        }),
      enabled: when,
      refetchInterval: refetchEvery ?? false,
    },
    queries,
  );
  const again = () => {
    if (when) void refetch();
  };
  return { data, error, isLoading: isPending && when, refetch: again };
}

export interface ChangeOptions<Input, Output> {
  /** Has to throw when it fails. */
  send: (input: Input) => Promise<Output>;
  /** What to load again afterwards. Each key also covers the longer keys that start with it. */
  refreshes?: readonly DataKey[] | undefined;
}

/** Changes a plugin's own data, such as in another service. */
export function useChange<Input = void, Output = void>({
  send,
  refreshes = [],
}: ChangeOptions<Input, Output>): Change<Input, Output> {
  const { queries } = useRequired(DataContext);
  return useSend(
    (input) => withRealErrors(() => send(input)),
    () => Promise.all(refreshes.map((key) => queries.invalidateQueries({ queryKey: ownKey(key) }))),
  );
}
