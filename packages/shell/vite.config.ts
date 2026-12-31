import { resolve } from "node:path";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { customUi } from "./custom-ui.ts";

const root = resolve(import.meta.dirname, "../..");
const backend = process.env.BACKEND_URL ?? "http://localhost:4000";
// Whole words, because plugins can have a page at `/authors`.
const proxy = { "^/(api|auth|webhooks)([/?]|$)": backend };

export default defineConfig({
  // `CUSTOM_UI_CONFIG` is relative to the root of the repo.
  plugins: [react(), customUi(resolve(root, process.env.CUSTOM_UI_CONFIG ?? "custom-ui.json"))],
  cacheDir: "../../node_modules/.vite",
  // The licenses of everything in the bundle. The backend does not serve this file.
  build: { license: { fileName: "licenses.md" } },
  // Keeps the page and the backend on one address, like in production.
  server: { proxy },
  preview: { proxy },
});
