import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const { version } = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));

export default defineConfig({
  define: { __APP_VERSION__: JSON.stringify(version) },
  clearScreen: false,
  resolve: {
    // The en-AU dictionary's files, which its package exports only to Node.
    alias: { "#dictionary": fileURLToPath(new URL("./node_modules/dictionary-en-au", import.meta.url)) },
  },
  build: {
    rollupOptions: {
      // The main window, and the tray icon's menu window.
      input: {
        main: fileURLToPath(new URL("./index.html", import.meta.url)),
        tray: fileURLToPath(new URL("./tray-menu.html", import.meta.url)),
      },
    },
  },
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
