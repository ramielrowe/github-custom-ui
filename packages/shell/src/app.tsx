import type { ApiClient, Registry } from "@github-custom-ui/sdk/shell";
import { PluginBoundary, SdkProvider } from "@github-custom-ui/sdk/shell";
import { createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router";
import { type ComponentType, useState } from "react";
import { Layout, SignIn } from "./layout.tsx";

type Page = Registry["pages"][number];

type PageViewProps = { page: Page; params: Record<string, string>; search: object };

function PageView({ page, params, search }: PageViewProps) {
  const Component = page.component as ComponentType<{ params: Record<string, string> }>;
  return (
    <PluginBoundary plugin={page.plugin} retryOn={{ address: JSON.stringify([params, search]) }}>
      <title>{`${page.title} · GitHub Custom UI`}</title>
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
    notFoundComponent: () => <p>There is no such page.</p>,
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

/** Comes back to this page after signing in. */
function SignInHere() {
  const { pathname, search } = window.location;
  // Two slashes at the start would mean another site.
  const returnTo = pathname.replace(/^\/+/, "/") + search;
  return <SignIn signInUrl={`/auth/sign-in?${new URLSearchParams({ returnTo })}`} />;
}

export function App({ api, registry }: { api: ApiClient; registry: Registry }) {
  const [router] = useState(() => createAppRouter(registry.pages));
  return (
    <SdkProvider
      api={api}
      registry={registry}
      loading={<p>Loading…</p>}
      failed={(error) => <p role="alert">{error.message}</p>}
      signedOut={<SignInHere />}
    >
      <RouterProvider router={router} />
    </SdkProvider>
  );
}
