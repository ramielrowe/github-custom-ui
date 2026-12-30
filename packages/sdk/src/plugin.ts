import type { ComponentType, ReactNode } from "react";
import type { Conclusion, RunState } from "./api.generated.ts";

/**
 * The places in standard pages that plugins can add to, with the props that each one passes.
 * A plugin that offers its own slots adds them here with `declare module "@github-custom-ui/sdk"`.
 */
export interface Slots {
  /** Below the repos on the home page. */
  "home.main": object;
  /** In the header, before the signed-in person. */
  "header.end": object;
}

/** The parts that a plugin can replace, with the props that each one gets. Plugins can add their own. */
export interface Replaceables {
  /** The frame around every page. `children` is the page. */
  layout: { children: ReactNode };
  "page.home": PageProps<"/">;
  /** What signed-out people see. Link to `signInUrl` with a normal `<a>`. */
  "page.sign-in": { signInUrl: string };
  "run-status": { state: RunState; conclusion: Conclusion | null };
}

type ParamName<Segment extends string> = Segment extends `$${infer Name}` ? Name : never;
type ParamNames<Path extends string> = Path extends `${infer Head}/${infer Rest}`
  ? ParamName<Head> | ParamNames<Rest>
  : ParamName<Path>;

/** The parameters in a path: `{ id: string }` for `/releases/$id`. */
export type PathParams<Path extends string> = { [Name in ParamNames<Path>]: string };

/** What the component of a page gets. */
export interface PageProps<Path extends string> {
  params: PathParams<Path>;
}

export interface Page<Path extends string = string> {
  /** Such as `/releases` or `/releases/$id`. */
  path: Path;
  title: string;
  component: ComponentType<PageProps<Path>>;
  /** Whether the page is in the navigation. A path with parameters cannot be. */
  navigation?: boolean;
}

export interface Plugin {
  /** Lowercase words joined by hyphens. */
  id: string;
  pages?: readonly Page[];
  /** Components for each slot, shown in this order. */
  slots?: { readonly [Name in keyof Slots]?: readonly ComponentType<Slots[Name]>[] };
  /** Only one plugin can replace each part. */
  replace?: { readonly [Name in keyof Replaceables]?: ComponentType<Replaceables[Name]> };
}

/** Describes a plugin. It has to be the default export of the plugin's package. */
export const definePlugin = (plugin: Plugin): Plugin => plugin;

/** Describes a page, and types its `params` from its path. */
export const definePage = <const Path extends string>(page: Page<Path>): Page => page as unknown as Page;
