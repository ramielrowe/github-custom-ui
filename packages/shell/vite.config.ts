import { resolve } from "node:path";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { customUi } from "./custom-ui.ts";

const root = resolve(import.meta.dirname, "../..");
const backend = process.env.BACKEND_URL ?? "http://localhost:4000";

export default defineConfig({
  // `CUSTOM_UI_CONFIG` is relative to the root of the repo.
  plugins: [react(), customUi(resolve(root, process.env.CUSTOM_UI_CONFIG ?? "custom-ui.json"))],
  cacheDir: "../../node_modules/.vite",
  // Keeps the page and the backend on one address, like in production.
  server: { proxy: { "/api": backend, "/auth": backend, "/webhooks": backend } },
  preview: { proxy: { "/api": backend, "/auth": backend } },
});
