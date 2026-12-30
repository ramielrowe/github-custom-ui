import {
  MutationCache,
  QueryCache,
  QueryClient,
  QueryClientProvider,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import type { Session } from "./api.generated.ts";
import type { ApiClient } from "./client.ts";
import { DataContext, RegistryContext, SessionContext } from "./context.ts";
import { ApiError, unwrap } from "./errors.ts";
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

/** Finds out who is signed in, and gives the SDK's hooks and components what they need. */
export function SdkProvider({ registry, ...props }: Props) {
  const [queries] = useState(() => new QueryClient({ defaultOptions: { queries: { retry: false } } }));
  return (
    <RegistryContext value={registry}>
      <QueryClientProvider client={queries}>
        <SessionGate {...props} />
      </QueryClientProvider>
    </RegistryContext>
  );
}

function SessionGate({ api, loading, failed, signedOut, children }: Omit<Props, "registry">) {
  const queries = useQueryClient();
  const session = useQuery<Session, ApiError>({
    queryKey: SESSION,
    queryFn: ({ signal }) => unwrap(api.GET("/session", { signal })),
  });
  const checkAgain = () => void queries.invalidateQueries({ queryKey: SESSION });
  // An earlier answer still counts when a later check fails.
  if (!session.data) return session.isError ? failed(session.error) : loading;
  if (session.data.status === "signed_out") return signedOut;

  const { person, organization, disabledActions } = session.data;
  const signOut = async () => {
    await unwrap(api.DELETE("/session"));
    queries.setQueryData<Session>(SESSION, { status: "signed_out" });
  };
  return (
    <SessionContext value={{ person, organization, disabledActions, signOut }}>
      <PersonData key={person.id} api={api} onSignedOut={checkAgain}>
        {children}
      </PersonData>
    </SessionContext>
  );
}

/** Holds the data of one person. It goes away with them, so the next person never sees it. */
function PersonData(props: { api: ApiClient; onSignedOut: () => void; children: ReactNode }) {
  const { api, onSignedOut, children } = props;
  const [queries] = useState(() => {
    const onError = (error: unknown) => {
      if (isCode(error, "not_signed_in")) onSignedOut();
    };
    return new QueryClient({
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
    });
  });
  return <DataContext value={{ api, queries }}>{children}</DataContext>;
}
