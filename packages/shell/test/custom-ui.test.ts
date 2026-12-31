import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { build, createServer, type Rolldown, type ViteDevServer } from "vite";
import { expect, test, vi } from "vitest";
import { contentSecurityPolicy, customUi, parseConfig } from "../custom-ui.ts";

const shell = resolve(import.meta.dirname, "..");

async function buildWith(config: string) {
  const result = (await build({
    root: shell,
    configFile: false,
    logLevel: "error",
    plugins: [customUi(resolve(shell, "../..", config))],
    build: { write: false },
  })) as Rolldown.RolldownOutput;
  const text = (file: Rolldown.OutputChunk | Rolldown.OutputAsset) =>
    file.type === "chunk" ? file.code : String(file.source);
  return {
    html: result.output.filter((file) => file.fileName === "index.html").map(text)[0] ?? "",
    css: result.output
      .filter((file) => file.fileName.endsWith(".css"))
      .map(text)
      .join("\n"),
    code: result.output
      .filter((file) => file.type === "chunk")
      .map(text)
      .join("\n"),
  };
}

test("builds in only the plugins that the operator lists", { timeout: 60_000 }, async () => {
  const standard = await buildWith("custom-ui.json");
  const example = await buildWith("examples/release-board/custom-ui.json");
  expect(standard.code).not.toContain("release-board");
  expect(example.code).toContain("release-board");

  const policy = contentSecurityPolicy([]);
  // It has to come first, and the page cannot have inline code, because the policy blocks it.
  expect(standard.html.replaceAll("&#39;", "'").replaceAll(/\s+</g, "<")).toContain(
    `<head><meta http-equiv="Content-Security-Policy" content="${policy}">`,
  );
  expect(standard.html).not.toMatch(/<script(?![^>]*\ssrc=)|<style|nonce/);
});

test("a plugin's theme and class names count only when it is listed", { timeout: 60_000 }, async () => {
  const [standard, own] = await Promise.all([
    buildWith("custom-ui.json"),
    buildWith("examples/own-look/custom-ui.json"),
  ]);
  expect(standard.css).toContain("--color-accent");
  expect(standard.css).not.toContain("bg-sidebar");
  expect(standard.code).toContain("GitHub Custom UI");

  expect(own.css).toContain(".bg-sidebar");
  expect(own.css).toMatch(/--color-accent:\s*#ffb454/);
  expect(own.css).not.toMatch(/--color-accent:[^;]*0969da/);
  expect(own.code).toContain("Acme Control Room");
});

test("a plugin's CSS cannot change the order of the layers", async () => {
  const folder = mkdtempSync(join(tmpdir(), "layers-"));
  try {
    writeFileSync(join(folder, "own.css"), "@layer utilities { .own { color: red } }");
    writeFileSync(join(folder, "index.js"), 'import "./own.css"; export default { id: "own" };');
    const config = join(folder, "custom-ui.json");
    writeFileSync(config, JSON.stringify({ plugins: [join(folder, "index.js")], connect: [] }));
    const { css } = await buildWith(config);
    expect(css).toContain(".own{");
    expect(css.indexOf("@layer theme")).toBeGreaterThanOrEqual(0);
    expect(css.indexOf("@layer theme")).toBeLessThan(css.indexOf("@layer utilities"));
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("refuses a plugin in a folder that Tailwind would misunderstand", async () => {
  const folder = mkdtempSync(join(tmpdir(), "{a,b}-"));
  try {
    writeFileSync(join(folder, "index.js"), 'export default { id: "own" };');
    const config = join(folder, "custom-ui.json");
    writeFileSync(config, JSON.stringify({ plugins: [join(folder, "index.js")], connect: [] }));
    await expect(buildWith(config)).rejects.toThrow("must not contain");
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("the development server knows the styles of an installed plugin, and a theme that is added later", {
  timeout: 60_000,
}, async () => {
  // Inside the project, so that the plugin is found by its name.
  const plugin = join(shell, "node_modules/test-look");
  const folder = mkdtempSync(join(tmpdir(), "development-"));
  mkdirSync(plugin, { recursive: true });
  let server: ViteDevServer | undefined;
  try {
    writeFileSync(
      join(plugin, "package.json"),
      JSON.stringify({ name: "test-look", main: "index.js", type: "module" }),
    );
    writeFileSync(join(plugin, "index.js"), 'export default { id: "test-look", uses: "mt-[123px]" };');
    // Vite does not watch installed plugins, but it does watch this one.
    writeFileSync(join(folder, "index.js"), 'export default { id: "own" };');
    const config = join(folder, "custom-ui.json");
    writeFileSync(config, JSON.stringify({ plugins: ["test-look", join(folder, "index.js")], connect: [] }));
    vi.stubEnv("CUSTOM_UI_CONFIG", config);
    server = await createServer({
      root: shell,
      // The real one, because a restart reads it again.
      configFile: join(shell, "vite.config.ts"),
      logLevel: "error",
      // Vite still writes there after it closes, so it cannot be in the folder that gets deleted.
      cacheDir: join(shell, "node_modules/.vite-test"),
      server: { port: 0 },
    });
    await server.listen();
    // So that the server has made its own copy of the plugin.
    await server.environments.client.depsOptimizer?.scanProcessing;
    const styles = async () => (await server?.transformRequest("/src/shell.css"))?.code ?? "";
    expect(await styles()).toContain("123px");
    writeFileSync(join(folder, "theme.css"), "@theme { --color-brand: #123456; }");
    await vi.waitFor(async () => expect(await styles()).toContain("--color-brand"), 10_000);
  } finally {
    await server?.close();
    vi.unstubAllEnvs();
    rmSync(plugin, { recursive: true });
    rmSync(folder, { recursive: true });
  }
});

test("finds the class names and the theme of an installed plugin", async () => {
  const folder = mkdtempSync(join(tmpdir(), "installed-"));
  try {
    const plugin = join(folder, "node_modules/@acme/look");
    mkdirSync(join(plugin, "dist"), { recursive: true });
    writeFileSync(join(plugin, "package.json"), JSON.stringify({ name: "@acme/look", type: "module" }));
    writeFileSync(join(plugin, "theme.css"), "@theme { --color-brand: #123456; }");
    // Without a name, it only says how to read the files beside it.
    writeFileSync(join(plugin, "dist/package.json"), JSON.stringify({ type: "module" }));
    writeFileSync(join(plugin, "dist/index.js"), 'export default { id: "look", uses: "mt-[123px]" };');
    writeFileSync(join(plugin, "dist/part.js"), 'export const part = "bg-brand";');
    const config = join(folder, "custom-ui.json");
    writeFileSync(config, JSON.stringify({ plugins: [join(plugin, "dist/index.js")], connect: [] }));

    const { css } = await buildWith(config);
    expect(css).toContain("margin-top:123px");
    expect(css).toMatch(/\.bg-brand\{background-color:var\(--color-brand\)/);
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("a plugin that brings its own copies of shared libraries gets the app's", async () => {
  const folder = mkdtempSync(join(tmpdir(), "copies-"));
  try {
    const shared = {
      "@github-custom-ui/sdk": "definePlugin",
      "@tanstack/query-core": "QueryCache",
      "@tanstack/history": "createHistory",
      "@tanstack/router-core": "redirect",
      "@tanstack/react-query": "QueryClient",
      "@tanstack/react-router": "useRouter",
      react: "useState",
      "react-dom": "flushSync",
    };
    const names = Object.values(shared);
    for (const [name, content] of Object.entries(shared)) {
      const copy = join(folder, "node_modules", name);
      mkdirSync(copy, { recursive: true });
      writeFileSync(join(copy, "package.json"), JSON.stringify({ name, main: "index.js", type: "module" }));
      writeFileSync(join(copy, "index.js"), `export const ${content} = () => "second copy of ${name}";`);
    }
    const imports = Object.entries(shared).map(([name, content]) => `import { ${content} } from "${name}";`);
    const plugin = `${imports.join("\n")}\nexport default { id: "own-copies", uses: [${names.join()}] };`;
    writeFileSync(join(folder, "index.js"), plugin);
    const config = join(folder, "custom-ui.json");
    writeFileSync(config, JSON.stringify({ plugins: [join(folder, "index.js")], connect: [] }));

    const { code } = await buildWith(config);
    expect(code).toContain("own-copies");
    expect(code).not.toContain("second copy");
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("the policy allows the services that the operator lists, and inline code only in development", () => {
  const policy = contentSecurityPolicy(["https://releases.example.com"]);
  expect(policy).toContain("connect-src 'self' https://releases.example.com;");
  expect(policy).toContain("script-src 'self';");
  expect(contentSecurityPolicy([], { development: true })).toContain(
    "script-src 'self' 'nonce-development';",
  );
});

test("refuses settings that would not do what they seem to", () => {
  const parse = (config: object) => () => parseConfig(JSON.stringify(config));
  expect(parse({ plugins: ["a"], connect: ["https://a.example"] })()).toEqual({
    plugins: ["a"],
    connect: ["https://a.example"],
  });
  expect(parse({ plugins: [], connect: [], plugin: "a" })).toThrow('unknown setting "plugin"');
  expect(parse({ plugins: [], connect: [], title: "Acme CI" })().title).toBe("Acme CI");
  expect(parse({ plugins: [], connect: [], title: " " })).toThrow('"title"');
  expect(parse({ plugins: "a", connect: [] })).toThrow('needs "plugins"');
  for (const address of [
    "https://a.example/",
    "https://a.example; script-src *",
    "https://*",
    "https://*.a.example",
    "*",
    "data:",
    "a.example",
  ]) {
    expect(parse({ plugins: [], connect: [address] }), address).toThrow("without a path");
  }
});
