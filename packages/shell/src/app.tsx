import { Alert, Loading, replaceable, useAppTitle } from "@github-custom-ui/sdk";
import type { ApiClient, Registry } from "@github-custom-ui/sdk/shell";
import { PluginBoundary, SdkProvider } from "@github-custom-ui/sdk/shell";
import { createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router";
import { type ComponentType, type ReactNode, useEffect, useState } from "react";
import { Layout } from "./layout.tsx";

type Page = Registry["pages"][number];

const NotFound = replaceable("page.not-found", () => <p>There is no such page.</p>);

type PageViewProps = { page: Page; params: Record<string, string>; search: object };

function PageView({ page, params, search }: PageViewProps) {
  const Component = page.component as ComponentType<{ params: Record<string, string> }>;
  const appTitle = useAppTitle();
  return (
    <PluginBoundary plugin={page.plugin} retryOn={{ address: JSON.stringify([params, search]) }}>
      <title>{`${page.title} · ${appTitle}`}</title>
      <Component params={params} />
    </PluginBoundary>
  );
}

function createAppRouter(pages: readonly Page[]) {
  const root = createRootRoute({
    component: () => (
      <Layout>
        <Outlet />
      </Layout>
    ),
    notFoundComponent: () => <NotFound />,
  });
  const routes = pages.map((page) => {
    const route = createRoute({
      getParentRoute: () => root,
      path: page.path,
      component: () => <PageView page={page} params={route.useParams()} search={route.useSearch()} />,
    });
    return route;
  });
  return createRouter({
    routeTree: root.addChildren(routes),
    // Plain text both ways. The router's own format turns a branch called `1` into a number.
    parseSearch: (search) => Object.fromEntries(new URLSearchParams(search)),
    stringifySearch: (search) => {
      const given = Object.entries(search).filter(([, value]) => value !== undefined);
      const text = new URLSearchParams(given as [string, string][]).toString();
      return text && `?${text}`;
    },
  });
}

/**
 * Leaves for the backend's sign-in page. The backend gives this app only to signed-in people, so nothing
 * of it may stay on screen.
 */
function SignedOut({ leaveFor }: { leaveFor: (address: string) => void }) {
  useEffect(() => {
    const { pathname, search } = window.location;
    // Two slashes at the start would mean another site.
    const returnTo = pathname.replace(/^\/+/, "/") + search;
    leaveFor(`/auth/signed-out?${new URLSearchParams({ returnTo })}`);
  }, [leaveFor]);
  return <Outside>You are signed out.</Outside>;
}

/** What shows while the layout cannot, because nobody is known to be signed in. */
const Outside = ({ children }: { children: ReactNode }) => (
  <div className="mx-auto max-w-page p-6">{children}</div>
);

interface AppProps {
  api: ApiClient;
  registry: Registry;
  /** Opens an address of the backend instead of this page. */
  leaveFor: (address: string) => void;
}

export function App({ api, registry, leaveFor }: AppProps) {
  const [router] = useState(() => createAppRouter(registry.pages));
  return (
    <SdkProvider
      api={api}
      registry={registry}
      loading={
        <Outside>
          <Loading />
        </Outside>
      }
      failed={(error) => (
        <Outside>
          <Alert>{error.message}</Alert>
        </Outside>
      )}
      signedOut={<SignedOut leaveFor={leaveFor} />}
    >
      <RouterProvider router={router} />
    </SdkProvider>
  );
}
