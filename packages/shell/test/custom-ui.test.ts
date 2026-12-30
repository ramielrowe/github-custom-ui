import { resolve } from "node:path";
import { build, type Rolldown } from "vite";
import { expect, test } from "vitest";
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
