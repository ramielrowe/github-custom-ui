import {
  type LinkProps,
  Link as RouterLink,
  useNavigate as useRouterNavigate,
  useSearch,
} from "@tanstack/react-router";
import type { AnchorHTMLAttributes } from "react";
import { RegistryContext, useRequired } from "./context.ts";
import type { PathParams } from "./plugin.ts";

export type SearchParams = Record<string, string | undefined>;

/** A page of the app, such as `{ to: "/releases/$id", params: { id: "7" } }`. */
export type Target<Path extends string> = {
  to: Path;
  /** What follows `?` in the address. */
  search?: SearchParams;
} & (keyof PathParams<Path> extends never ? { params?: never } : { params: PathParams<Path> });

// The router types its links by a fixed list of pages, but plugins decide which pages exist.
const forRouter = ({ to, params, search }: { to: string; params?: object; search?: SearchParams }) =>
  ({ to, params: params ?? {}, search: search ?? {} }) as object;

/** Links to a page of the app. The link to the current page gets `aria-current="page"`. */
export function Link<const Path extends string>(
  props: Target<Path> & Omit<AnchorHTMLAttributes<HTMLAnchorElement>, "href">,
) {
  const { to, params, search, ...anchor } = props;
  const router = {
    ...anchor,
    ...forRouter(props),
    activeOptions: { exact: to === "/", includeSearch: false },
  };
  return <RouterLink {...(router as LinkProps)} />;
}

/** Returns a function that opens a page of the app. */
export function useNavigate() {
  const navigate = useRouterNavigate();
  return <const Path extends string>(to: Target<Path> & { replace?: boolean }): void => {
    void navigate({ ...forRouter(to), replace: to.replace ?? false });
  };
}

/** What follows `?` in the address, and a function that changes some of it. */
export function useSearchParams(): [SearchParams, (changes: SearchParams) => void] {
  const search = useSearch({ strict: false }) as SearchParams;
  const navigate = useRouterNavigate();
  const change = (changes: SearchParams) =>
    void navigate({
      to: ".",
      search: (now: SearchParams) => ({ ...now, ...changes }),
      replace: true,
      resetScroll: false,
    } as object);
  return [search, change];
}

/** The pages to show in the navigation, for a plugin that replaces the layout. */
export function useNavigation(): { path: string; title: string }[] {
  return useRequired(RegistryContext)
    .pages.filter((page) => page.navigation)
    .map(({ path, title }) => ({ path, title }));
}
