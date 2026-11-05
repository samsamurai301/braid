import { defineConfig } from '@playwright/test';

// Runs against a live daemon: set BRAID_URL (default http://127.0.0.1:7471)
// and BRAID_TOKEN (the contents of ~/.braid/token, or $BRAID_HOME/token).
export default defineConfig({
  testDir: 'e2e',
  outputDir: 'test-results',
  reporter: 'list',
  timeout: 30_000,
  use: {
    baseURL: process.env.BRAID_URL ?? 'http://127.0.0.1:7471',
    browserName: 'chromium',
    launchOptions: {
      // WebGL2 without a GPU, for CI and headless runs.
      args: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
    },
  },
});
