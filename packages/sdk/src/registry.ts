import type { ComponentType } from "react";
import type { Page, Plugin } from "./plugin.ts";

export interface Contribution {
  plugin: string;
  // Its real props are checked where plugins are defined and where parts are shown.
  component: ComponentType<object>;
}

/** What all plugins add together. */
export interface Registry {
  /** The name of the app. */
  title: string;
  pages: readonly (Page & { plugin: string })[];
  slots: ReadonlyMap<string, readonly Contribution[]>;
  replacements: ReadonlyMap<string, Contribution>;
}

/** Addresses that belong to the backend. */
const RESERVED = ["api", "assets", "auth", "deploy-check", "health", "live-data", "webhooks"];
const PATH = /^\/$|^(\/(\$[A-Za-z]\w*|[a-z0-9][a-z0-9._-]*))+$/;

/** Combines the plugins. Throws when they do not fit together, because no order would be right. */
export function createRegistry(plugins: readonly Plugin[], title = "GitHub Custom UI"): Registry {
  const pages: (Page & { plugin: string })[] = [];
  const slots = new Map<string, Contribution[]>();
  const replacements = new Map<string, Contribution>();
  const ids = new Set<string>();
  const paths = new Map<string, string>();

  for (const { id, ...plugin } of plugins) {
    if (!/^[a-z0-9]+(-[a-z0-9]+)*$/.test(id)) throw new Error(`"${id}" is not a valid plugin id`);
    if (ids.has(id)) throw new Error(`Two plugins have the id "${id}"`);
    ids.add(id);

    for (const page of plugin.pages ?? []) {
      const { path } = page;
      if (!PATH.test(path)) throw new Error(`Plugin "${id}" has a page with the invalid path "${path}"`);
      if (RESERVED.includes(path.split("/")[1] ?? "")) {
        throw new Error(`Plugin "${id}" has a page at "${path}", which belongs to the backend`);
      }
      if (page.navigation && path.includes("$")) {
        throw new Error(`Plugin "${id}" has "${path}" in the navigation, but it needs parameters`);
      }
      // `/runs/$a` and `/runs/$b` match the same addresses.
      const pattern = path.replaceAll(/\$\w+/g, "$");
      const other = paths.get(pattern);
      if (other) throw new Error(`Plugins "${other}" and "${id}" both have a page at "${path}"`);
      paths.set(pattern, id);
      pages.push({ ...page, plugin: id });
    }

    for (const [name, components] of Object.entries(plugin.slots ?? {})) {
      const filled = slots.get(name) ?? [];
      filled.push(
        ...components.map((component) => ({ plugin: id, component: component as ComponentType<object> })),
      );
      slots.set(name, filled);
    }

    for (const [name, component] of Object.entries(plugin.replace ?? {})) {
      const other = replacements.get(name);
      if (other) throw new Error(`Plugins "${other.plugin}" and "${id}" both replace "${name}"`);
      replacements.set(name, { plugin: id, component: component as ComponentType<object> });
    }
  }
  return { title, pages, slots, replacements };
}
