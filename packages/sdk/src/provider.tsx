import { MutationCache, QueryCache, QueryClient, useQuery } from "@tanstack/react-query";
import { type ReactNode, useEffect, useState } from "react";
import type { Session } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import { DataContext, RegistryContext, SessionContext } from "./context.ts";
import { ApiError, unwrap } from "./errors.ts";
import { followChanges } from "./live.ts";
import type { Registry } from "./registry.ts";

const SESSION = ["session"];

const isCode = (error: unknown, ...codes: ApiError["code"][]) =>
  error instanceof ApiError && codes.includes(error.code);

interface Props {
  api: ApiClient;
  registry: Registry;
  loading: ReactNode;
  failed: (error: ApiError) => ReactNode;
  signedOut: ReactNode;
  /** What signed-in people see. The SDK's hooks work only in here. */
  children: ReactNode;
}

/** Lets the queries react when the person returns to the tab or gets back online. */
function useMounted(queries: QueryClient) {
  useEffect(() => {
    queries.mount();
    return () => queries.unmount();
  }, [queries]);
}

/** Calls `check` when another tab has a different person, because all tabs share one session. */
function useOtherTabs(person: number | null | undefined, check: () => void) {
  useEffect(() => {
    if (person === undefined) return;
    const tabs = new BroadcastChannel("custom-ui-session");
    tabs.onmessage = ({ data }) => {
      if (data !== person) check();
    };
    tabs.postMessage(person);
    return () => tabs.close();
  }, [person, check]);
}

/** Finds out who is signed in, and gives the SDK's hooks and components what they need. */
export function SdkProvider({ api, registry, loading, failed, signedOut, children }: Props) {
  // There is no `QueryClientProvider` on purpose. A plugin would find this client, which outlives the person.
  const [queries] = useState(() => new QueryClient({ defaultOptions: { queries: { retry: false } } }));
  const [checkAgain] = useState(() => () => void queries.invalidateQueries({ queryKey: SESSION }));
  useMounted(queries);
  const { data: session, error } = useQuery<Session, ApiError>(
    { queryKey: SESSION, queryFn: ({ signal }) => unwrap(api.GET("/session", { signal })) },
    queries,
  );
  useOtherTabs(session && (session.status === "signed_in" ? session.person.id : null), checkAgain);

  const signOut = async () => {
    await unwrap(api.DELETE("/session"));
    // The answer to an earlier check could still say that the person is signed in.
    await queries.cancelQueries({ queryKey: SESSION });
    queries.setQueryData<Session>(SESSION, { status: "signed_out" });
  };

  const show = () => {
    // An earlier answer still counts when a later check fails.
    if (!session) return error ? failed(error) : loading;
    if (session.status === "signed_out") return signedOut;
    const { person, organization, disabledActions } = session;
    return (
      <SessionContext value={{ person, organization, disabledActions, signOut }}>
        <PersonData key={person.id} api={api} personId={person.id} onPersonGone={checkAgain}>
          {children}
        </PersonData>
      </SessionContext>
    );
  };
  return <RegistryContext value={registry}>{show()}</RegistryContext>;
}

/** Holds the data of one person. It goes away with them, so the next person never sees it. */
function PersonData(props: {
  api: ApiClient;
  personId: number;
  onPersonGone: () => void;
  children: ReactNode;
}) {
  const { personId, onPersonGone, children } = props;
  const [api] = useState(() => props.api.as(personId));
  const [onError] = useState(() => (error: unknown) => {
    if (isCode(error, "not_signed_in", "person_changed")) onPersonGone();
  });
  const [queries] = useState(
    () =>
      new QueryClient({
        queryCache: new QueryCache({ onError }),
        mutationCache: new MutationCache({ onError }),
        defaultOptions: {
          queries: {
            // Each answer can cost the person some of GitHub's hourly limit.
            staleTime: 30_000,
            retry: (failures, error) => failures < 2 && isCode(error, "unreachable", "github_unavailable"),
          },
          // The browser can wrongly report that it is offline, and a paused change would be sent much later.
          mutations: { networkMode: "always" },
        },
      }),
  );
  useMounted(queries);
  useEffect(() => followChanges({ api, queries, onError }), [api, queries, onError]);
  return <DataContext value={{ api, queries }}>{children}</DataContext>;
}
