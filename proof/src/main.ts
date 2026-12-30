import { setTimeout as sleep } from "node:timers/promises";
import { Gate } from "./gate.ts";
import { pageServer, publicServer } from "./server.ts";
import { tunnelUrl } from "./tunnel.ts";

const PUBLIC_PORT = 8787;
const PAGE_PORT = 8788;

function setting(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`Missing ${name}. Start this with docker compose, as README.md describes.`);
  return value;
}

const metrics = setting("TUNNEL_METRICS");
console.log("Waiting for the tunnel...");
let publicUrl: string | undefined;
while (!(publicUrl = await tunnelUrl(metrics))) await sleep(1_000);

const gate = new Gate({
  org: setting("GATE_ORG"),
  repo: setting("GATE_REPO"),
  dataDir: setting("DATA_DIR"),
  publicUrl,
});
try {
  await gate.resume();
} catch (error) {
  console.error(`Could not use the saved app: ${(error as Error).message}`);
  console.error("If you deleted the app on GitHub, run: docker compose down --volumes");
  process.exit(1);
}

// Inside the container only. compose.yaml publishes the page to this machine and nothing else.
publicServer(gate).listen(PUBLIC_PORT, "0.0.0.0");
pageServer(gate, PAGE_PORT).listen(PAGE_PORT, "0.0.0.0", () => {
  console.log(`\nReady. Open http://127.0.0.1:${PAGE_PORT}\n`);
});

// A restarted tunnel gets a new address, which the app and the repo do not know about yet.
while (true) {
  await sleep(15_000);
  const current = await tunnelUrl(metrics);
  if (current && current !== publicUrl) {
    console.error("The tunnel has a new address. Restarting.");
    process.exit(1);
  }
}
