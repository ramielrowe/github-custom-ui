import { randomBytes } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { Proof } from "./proof.ts";
import { pageServer, publicServer } from "./server.ts";

const PUBLIC_PORT = 8787;
const PAGE_PORT = 8788;

const { values } = parseArgs({
  options: {
    org: { type: "string" },
    "app-id": { type: "string" },
    "client-id": { type: "string" },
    "public-url": { type: "string" },
    repo: { type: "string", multiple: true, default: ["custom-ui-test"] },
    credentials: { type: "string", default: join(homedir(), ".config", "gate-test") },
  },
});

function fail(message: string): never {
  console.error(message);
  process.exit(1);
}

function required(name: "org" | "app-id" | "client-id" | "public-url"): string {
  return values[name] ?? fail(`Missing --${name}. See README.md.`);
}

function secret(name: string): string {
  const path = join(values.credentials, name);
  try {
    if (process.platform !== "win32" && statSync(path).mode & 0o077) {
      fail(`Other users on this machine can read ${path}. Run: chmod 600 "${path}"`);
    }
    return readFileSync(path, "utf8").trim();
  } catch (error) {
    return fail(`Could not read ${path}: ${(error as NodeJS.ErrnoException).code}`);
  }
}

const publicUrl = new URL(required("public-url"));
if (publicUrl.protocol !== "https:") fail("--public-url must start with https://");

const proof = new Proof({
  org: required("org"),
  appId: required("app-id"),
  clientId: required("client-id"),
  publicUrl: publicUrl.origin,
  privateKey: secret("private-key.pem"),
  clientSecret: secret("client-secret"),
  webhookSecret: randomBytes(32).toString("hex"),
  repos: values.repo,
});

publicServer(proof).listen(PUBLIC_PORT, "127.0.0.1", async () => {
  try {
    await proof.connectWebhook();
  } catch (error) {
    fail(`Could not set up webhooks: ${(error as Error).message}`);
  }
  pageServer(proof, PAGE_PORT).listen(PAGE_PORT, "127.0.0.1", () => {
    console.log(`\nSet BACKEND_URL to ${publicUrl.origin} in: ${proof.repos.join(", ")}`);
    console.log(`Then open http://127.0.0.1:${PAGE_PORT}\n`);
  });
});
