import { defineConfig, devices } from "@playwright/test";

/** Pure WebGL2 / shader tests: no Rust server required, parallel-safe, CI-ready. */
export default defineConfig({
  testDir: "./tests/webgl",
  outputDir: "../target/agent-reports/playwright-results",
  fullyParallel: true,
  retries: 0,
  reporter: [["list"]],
  timeout: 30_000,
  use: {
    baseURL: "http://127.0.0.1:5173",
    viewport: { width: 1280, height: 720 },
    trace: "retain-on-failure",
  },
  projects: [
    {
      name: "webgl",
      use: { ...devices["Desktop Chrome"] },
    },
  ],
  webServer: {
    command: "pnpm dev",
    url: "http://127.0.0.1:5173",
    reuseExistingServer: !process.env.CI,
    timeout: 30_000,
  },
});
