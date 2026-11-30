import { defineConfig } from "vite";

// Tauri drives this dev server, so the port must be fixed and the process must
// fail loudly rather than silently hop to another one — otherwise Tauri loads a
// stale bundle from a port nothing is serving.
export default defineConfig({
  clearScreen: false,
  server: {
    port: 5183,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "es2021",
    minify: "esbuild",
    sourcemap: false,
  },
});
