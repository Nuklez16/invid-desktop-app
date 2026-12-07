import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

// The setup window's frontend. Its source lives in src/setup/ and shares the
// app's tokens, fonts, brand mark and components; only the entry is here.
const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

export default defineConfig({
  root: fileURLToPath(new URL(".", import.meta.url)),
  define: { __APP_VERSION__: JSON.stringify(version) },
  clearScreen: false,
  build: {
    outDir: fileURLToPath(new URL("../dist-setup", import.meta.url)),
    emptyOutDir: true,
  },
  server: {
    port: 1421,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
