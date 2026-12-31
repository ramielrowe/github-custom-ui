import type { ReactNode } from "react";
import type { ApiError } from "../errors.ts";
import { Alert, Loading } from "../extend.tsx";
import type { Loaded, LoadedList } from "../requests.ts";
import { Button } from "./button.tsx";

/** Says why something failed, and offers to try again. Shows nothing without an error. */
export function Problem({ error, retry }: { error: ApiError | Error | null; retry?: () => void }) {
  if (!error) return null;
  const retryAt = "retryAt" in error ? error.retryAt : null;
  return (
    <Alert>
      {error.message}
      {retryAt && ` Try again after ${retryAt.toLocaleTimeString()}.`}
      {retry && (
        <>
          {" "}
          <Button onClick={retry}>Try again</Button>
        </>
      )}
    </Alert>
  );
}

/** Shows how loading goes. `children` shows the data, once there is some. */
export function Load<T>({ from, children }: { from: Loaded<T, Error>; children: (data: T) => ReactNode }) {
  return (
    <>
      <Problem error={from.error} retry={from.refetch} />
      {from.isLoading && <Loading />}
      {from.data !== undefined && children(from.data)}
    </>
  );
}

interface ItemsProps<T> {
  from: LoadedList<T>;
  /** What to say when there are none. */
  empty: ReactNode;
  children: (items: T[]) => ReactNode;
}

/** Like `Load`, for a list that comes in parts. */
export function Items<T>({ from, empty, children }: ItemsProps<T>) {
  return (
    <Load from={from}>
      {(items) => (
        <>
          {items.length > 0 ? children(items) : !from.hasMore && <p className="my-4 text-muted">{empty}</p>}
          {from.hasMore && (
            <Button onClick={from.loadMore} disabled={from.isLoadingMore}>
              Show more
            </Button>
          )}
        </>
      )}
    </Load>
  );
}
