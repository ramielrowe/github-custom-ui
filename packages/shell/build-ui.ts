/**
 * Builds the frontend with the plugins of another repo, which is in this folder. Only for the builder image.
 * With `--check-types`, it checks the types of the plugins that are in the repo, and builds nothing.
 * Plugins are the repo's own package, its workspaces, or packages that it installs.
 */
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { parseConfig } from "./custom-ui.ts";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { "check-types": { type: "boolean", default: false } },
});
const [repo = "/ui", output = "/srv/frontend"] = positionals.map((path) => resolve(path));
const app = resolve(import.meta.dirname, "../..");

const run = (folder: string, command: string, ...options: string[]) =>
  execFileSync(command, options, { cwd: folder, stdio: "inherit" });

/** Checks what the plugins import, starting with the file that each one exports. */
function checkTypes(plugins: readonly string[]) {
  // Installed packages are not the repo's to fix.
  const own = plugins.filter(
    (name) =>
      !realpathSync(join(app, "node_modules", name))
        .split(/[\\/]/)
        .includes("node_modules"),
  );
  const folder = mkdtempSync(join(app, "check-types-"));
  try {
    const config = {
      extends: join(app, "tsconfig.base.json"),
      compilerOptions: {
        jsx: "react-jsx",
        types: ["vite/client"],
        // The repo does not have these. It has to use the copies that the build uses.
        paths: {
          "@github-custom-ui/sdk": [join(app, "packages/sdk/src/index.ts")],
          "@github-custom-ui/sdk/preview": [join(app, "packages/sdk/src/preview.ts")],
          react: [join(app, "node_modules/@types/react")],
          "react/*": [join(app, "node_modules/@types/react/*")],
          "react-dom": [join(app, "node_modules/@types/react-dom")],
          "react-dom/*": [join(app, "node_modules/@types/react-dom/*")],
        },
      },
      files: ["plugins.ts"],
    };
    writeFileSync(join(folder, "tsconfig.json"), JSON.stringify(config));
    // Without a use of what they export, TypeScript says nothing about a file that is missing.
    const imports = own.map((name, index) => `import p${index} from ${JSON.stringify(name)};`);
    const names = own.map((_, index) => `p${index}`).join(", ");
    writeFileSync(
      join(folder, "plugins.ts"),
      `import type { Plugin } from "@github-custom-ui/sdk";\n${imports.join("\n")}\n[${names}] satisfies Plugin[];\n`,
    );
    run(app, "npx", "tsc", "-p", folder);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

function build() {
  const config = resolve(repo, process.env.CUSTOM_UI_CONFIG ?? "custom-ui.json");
  if (!existsSync(config)) throw new Error(`There is no ${config}. Copy your repo to ${repo} first`);
  const { plugins } = parseConfig(readFileSync(config, "utf8"));

  let ownName: unknown;
  if (existsSync(join(repo, "package.json"))) {
    ownName = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")).name;
    const locked = existsSync(join(repo, "package-lock.json"));
    run(repo, "npm", locked ? "ci" : "install", "--no-audit", "--no-fund");
  }

  for (const name of plugins) {
    const installed = join(repo, "node_modules", name);
    const place = join(app, "node_modules", name);
    if (name === ownName || existsSync(installed)) {
      // A link, so that the plugin still finds its own dependencies.
      rmSync(place, { recursive: true, force: true });
      mkdirSync(dirname(place), { recursive: true });
      symlinkSync(name === ownName ? repo : realpathSync(installed), place);
    } else if (!existsSync(place)) {
      throw new Error(`custom-ui.json lists "${name}", which is neither in your repo nor installed by it`);
    }
  }

  if (values["check-types"]) return checkTypes(plugins);
  process.env.CUSTOM_UI_CONFIG = config;
  run(join(app, "packages/shell"), "npx", "vite", "build", "--outDir", output, "--emptyOutDir");
}

try {
  build();
} catch (error) {
  console.error(`build-ui: ${error instanceof Error ? error.message : error}`);
  process.exit(1);
}
