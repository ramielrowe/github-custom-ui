import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const backend = process.env.BACKEND_URL ?? "http://localhost:4000";

export default defineConfig({
  plugins: [react()],
  cacheDir: "../../node_modules/.vite",
  // Keeps the page and the backend on one address, like in production.
  server: { proxy: { "/api": backend, "/auth": backend, "/webhooks": backend } },
});
