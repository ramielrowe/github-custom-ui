import { readFileSync } from "node:fs";
import type { Plugin } from "vite";

const VIRTUAL = "virtual:custom-ui-plugins";
/** Only in development, where Vite adds its own inline scripts and styles. */
const NONCE = "development";
/** Where avatars come from in the development stack. */
const SIMULATED_GITHUB = "http://localhost:4010";

export interface CustomUiConfig {
  /** The npm packages of the plugins, in the order in which they fill slots. */
  plugins: string[];
  /** Addresses of other services that plugins call, such as `https://releases.example.com`. */
  connect: string[];
}

const isTextList = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((item) => typeof item === "string");

/** Reads what the operator chose. Anything unexpected is an error, because it ends up in code and a policy. */
export function parseConfig(text: string): CustomUiConfig {
  const { plugins, connect, ...others } = JSON.parse(text) as Record<string, unknown>;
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
  return { plugins, connect };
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
export function customUi(configFile: string): Plugin {
  const read = () => parseConfig(readFileSync(configFile, "utf8"));
  let development = false;
  return {
    name: "custom-ui",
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
      };
    },
    resolveId: (id) => (id === VIRTUAL ? `\0${VIRTUAL}` : undefined),
    load(id) {
      if (id !== `\0${VIRTUAL}`) return;
      this.addWatchFile(configFile);
      const { plugins } = read();
      const imports = plugins.map((name, index) => `import p${index} from ${JSON.stringify(name)};`);
      return `${imports.join("\n")}\nexport default [${plugins.map((_, index) => `p${index}`).join(", ")}];`;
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
