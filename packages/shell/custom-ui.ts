import { existsSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import { createIdResolver, normalizePath, type Plugin, type ViteDevServer } from "vite";

const VIRTUAL = "virtual:custom-ui-plugins";
const STYLES = normalizePath(join(import.meta.dirname, "src/shell.css"));
/** Only in development, where Vite adds its own inline scripts and styles. */
const NONCE = "development";
/** Where avatars come from in the development stack. */
const SIMULATED_GITHUB = "http://localhost:4010";

export interface CustomUiConfig {
  /** The npm packages of the plugins, in the order in which they fill slots. */
  plugins: string[];
  /** Addresses of other services that plugins call, such as `https://releases.example.com`. */
  connect: string[];
  /** The name of the app, in its header and in the title of each page. */
  title?: string;
}

const isTextList = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((item) => typeof item === "string");

/** Reads what the operator chose. Anything unexpected is an error, because it ends up in code and a policy. */
export function parseConfig(text: string): CustomUiConfig {
  const { plugins, connect, title, ...others } = JSON.parse(text) as Record<string, unknown>;
  const [other] = Object.keys(others);
  if (other !== undefined) throw new Error(`custom-ui.json has the unknown setting "${other}"`);
  if (!isTextList(plugins)) throw new Error('custom-ui.json needs "plugins", a list of package names');
  if (!isTextList(connect)) throw new Error('custom-ui.json needs "connect", a list of addresses');
  for (const address of connect) {
    // A path or a wildcard would allow something else than it seems to, and a semicolon a new directive.
    if (!/^https?:\/\/[a-z0-9.-]+(:\d+)?$/.test(address)) {
      throw new Error(`"${address}" in custom-ui.json has to be an address without a path or a final slash`);
    }
  }
  if (title === undefined) return { plugins, connect };
  if (typeof title !== "string" || !title.trim())
    throw new Error('"title" in custom-ui.json has to be a text');
  return { plugins, connect, title };
}

/** The folder of the package that a file belongs to. */
function packageFolder(file: string): string {
  const start = dirname(file);
  for (let folder = start; folder !== dirname(folder); folder = dirname(folder)) {
    const about = join(folder, "package.json");
    // Some packages have more of these files inside, but those have no name.
    if (existsSync(about) && JSON.parse(readFileSync(about, "utf8")).name) return folder;
  }
  return start;
}

/** Lets Tailwind find the class names in these packages, and read the `theme.css` of each plugin. */
function stylesFor(sdk: string, plugins: readonly string[]): string {
  const path = (...parts: string[]) => {
    const file = normalizePath(relative(dirname(STYLES), join(...parts)));
    // Tailwind would read these as patterns, and silently find nothing.
    if (/[*?{}"]/.test(file)) throw new Error(`The path "${file}" must not contain any of * ? { } "`);
    return JSON.stringify(file.startsWith(".") ? file : `./${file}`);
  };
  const themes = plugins.filter((folder) => existsSync(join(folder, "theme.css")));
  return [
    // With `static`, all of a theme's variables are there for normal CSS files too.
    ...themes.map((folder) => `@import ${path(folder, "theme.css")} theme(static);`),
    '@source ".";',
    ...[join(sdk, "src"), ...plugins].map((folder) => `@source ${path(folder)};`),
  ].join("\n");
}

/** Limits what the page can load and contact, even if someone manages to put their own markup in it. */
export function contentSecurityPolicy(connect: readonly string[], { development = false } = {}): string {
  const inline = development ? [`'nonce-${NONCE}'`] : [];
  const directives = {
    "default-src": ["'none'"],
    "script-src": ["'self'", ...inline],
    "style-src": ["'self'", ...inline],
    "img-src": [
      "'self'",
      "data:",
      "https://avatars.githubusercontent.com",
      ...(development ? [SIMULATED_GITHUB] : []),
    ],
    "font-src": ["'self'"],
    "connect-src": ["'self'", ...connect],
    "form-action": ["'self'"],
    "base-uri": ["'none'"],
  };
  return Object.entries(directives)
    .map(([name, sources]) => [name, ...sources].join(" "))
    .join("; ");
}

/** Builds the plugins from the operator's file into the frontend, and sets its content security policy. */
export function customUi(configFile: string): Plugin[] {
  // Its first part adds to the stylesheet, so it has to come before Tailwind.
  return [plugins(configFile), ...tailwindcss()];
}

function plugins(configFile: string): Plugin {
  const read = () => parseConfig(readFileSync(configFile, "utf8"));
  let development = false;
  let server: ViteDevServer | undefined;
  /** Where the plugins can have a `theme.css`. */
  let themes: string[] = [];
  return {
    name: "custom-ui",
    enforce: "pre",
    config: (_config, { command, isPreview }) => {
      development = command === "serve" && !isPreview;
      return {
        ...(development && { html: { cspNonce: NONCE } }),
        // Two copies of any of these would not know about each other.
        resolve: {
          dedupe: [
            "react",
            "react-dom",
            "@tanstack/query-core",
            "@tanstack/react-query",
            "@tanstack/history",
            "@tanstack/react-router",
            "@tanstack/router-core",
            "@github-custom-ui/sdk",
          ],
        },
        // No test covers this. Otherwise the development server puts a copy of the SDK into each installed plugin.
        optimizeDeps: { exclude: ["@github-custom-ui/sdk"] },
        // The policy blocks fonts that are part of a CSS file.
        build: { assetsInlineLimit: (file) => (/\.(woff2?|ttf|otf)$/.test(file) ? false : undefined) },
      };
    },
    configureServer(started) {
      server = started;
      // Tailwind keeps the list of plugins and themes that it started with.
      const restart = () => void started.restart();
      const config = normalizePath(configFile);
      started.watcher.add(config);
      started.watcher.on("change", (file) => normalizePath(file) === config && restart());
      started.watcher.on("add", (file) => themes.includes(normalizePath(file)) && restart());
    },
    resolveId: (id) => (id === VIRTUAL ? `\0${VIRTUAL}` : undefined),
    load(id) {
      if (id !== `\0${VIRTUAL}`) return;
      this.addWatchFile(configFile);
      const { plugins, title } = read();
      const imports = plugins.map((name, index) => `import p${index} from ${JSON.stringify(name)};`);
      return `${imports.join("\n")}\nexport default [${plugins.map((_, index) => `p${index}`).join(", ")}];
export const title = ${JSON.stringify(title)};`;
    },
    async transform(code, id) {
      if (id.split("?")[0] !== STYLES) return;
      this.addWatchFile(configFile);
      const resolve = createIdResolver(this.environment.config);
      const folderOf = async (name: string) => {
        // `this.resolve` would give the development server's own copy of an installed plugin.
        const found = await resolve(this.environment, name, id);
        if (!found) throw new Error(`custom-ui.json lists "${name}", which is not installed`);
        return packageFolder(found);
      };
      const folders = await Promise.all(read().plugins.map(folderOf));
      themes = folders.map((folder) => normalizePath(join(folder, "theme.css")));
      server?.watcher.add(themes);
      return `${code}\n${stylesFor(await folderOf("@github-custom-ui/sdk"), folders)}`;
    },
    transformIndexHtml: () => [
      {
        tag: "meta",
        attrs: {
          "http-equiv": "Content-Security-Policy",
          content: contentSecurityPolicy(read().connect, { development }),
        },
        // It covers only what comes after it.
        injectTo: "head-prepend",
      },
    ],
  };
}
