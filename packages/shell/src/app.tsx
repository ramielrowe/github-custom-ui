import type { ApiClient } from "@github-custom-ui/sdk";
import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import {
  createRootRouteWithContext,
  createRoute,
  createRouter,
  Outlet,
  RouterProvider,
} from "@tanstack/react-router";
import { useState } from "react";

const rootRoute = createRootRouteWithContext<{ api: ApiClient }>()({
  component: () => (
    <>
      <header>
        <h1>GitHub Custom UI</h1>
      </header>
      <main>
        <Outlet />
      </main>
    </>
  ),
  notFoundComponent: () => <p>There is no such page.</p>,
});

const homeRoute = createRoute({ getParentRoute: () => rootRoute, path: "/", component: Home });

function Home() {
  const { api } = homeRoute.useRouteContext();
  const session = useQuery({
    queryKey: ["session"],
    queryFn: async ({ signal }) => {
      const { data, error } = await api.GET("/session", { signal });
      if (error) throw new Error(error.error.message);
      return data;
    },
  });
  if (session.isPending) return <p>Loading…</p>;
  if (session.isError) return <p role="alert">The backend cannot be reached.</p>;
  if (session.data.status === "signed_out") return <p>You are not signed in.</p>;
  return <p>Signed in as {session.data.person.login}.</p>;
}

function createAppRouter(api: ApiClient) {
  return createRouter({ routeTree: rootRoute.addChildren([homeRoute]), context: { api } });
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof createAppRouter>;
  }
}

export function App({ api }: { api: ApiClient }) {
  const [router] = useState(() => createAppRouter(api));
  const [queries] = useState(() => new QueryClient({ defaultOptions: { queries: { retry: false } } }));
  return (
    <QueryClientProvider client={queries}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  );
}
