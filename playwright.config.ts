import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests/e2e",
  use: {
    baseURL: "http://localhost:4173",
    launchOptions: { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE },
  },
  // Locally, servers already running on these ports are used as they are, so
  // several specs can be run at once against one build. CI starts its own.
  webServer: [
    {
      command: "npm run preview -- --port 4173 --strictPort",
      url: "http://localhost:4173",
      reuseExistingServer: !process.env.CI,
    },
    {
      // Invid.au Setup (setup/vite.config.ts), for tests/e2e/setup.spec.ts.
      command: "npm run preview:setup -- --port 4174 --strictPort",
      url: "http://localhost:4174",
      reuseExistingServer: !process.env.CI,
    },
  ],
});
