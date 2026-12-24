import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  // The end-to-end tests in e2e/ run under node --test (npm run e2e), not vitest.
  test: { include: ["src/**/*.test.ts"] },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
