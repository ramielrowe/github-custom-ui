/**
 * Builds the frontend with the plugins of another repo, which is in this folder. Only for the builder image.
 * Plugins are the repo's own package, its workspaces, or packages that it installs.
 */
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { parseConfig } from "./custom-ui.ts";

const [repo = "/ui", output = "/srv/frontend"] = process.argv.slice(2).map((path) => resolve(path));
const app = resolve(import.meta.dirname, "../..");

const run = (folder: string, command: string, ...options: string[]) =>
  execFileSync(command, options, { cwd: folder, stdio: "inherit" });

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

  process.env.CUSTOM_UI_CONFIG = config;
  run(join(app, "packages/shell"), "npx", "vite", "build", "--outDir", output, "--emptyOutDir");
}

try {
  build();
} catch (error) {
  console.error(`build-ui: ${error instanceof Error ? error.message : error}`);
  process.exit(1);
}
