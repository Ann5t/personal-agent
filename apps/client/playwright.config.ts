import { defineConfig } from '@playwright/test'
const win = process.platform === 'win32'
export default defineConfig({
  testDir: 'tests',
  // Long end-to-end backups/streams can sit near 40s on loaded two-worker runners.
  // Give assertions/testing more slack instead of masking flakes with automatic retries.
  timeout: 60_000,
  expect: { timeout: 10_000 },
  fullyParallel: false,
  outputDir: process.env.PA_TEST_OUTPUT || 'test-results',
  workers: 2,
  use: {
    locale: 'zh-CN',
    viewport: { width: 1280, height: 850 },
    reducedMotion: 'reduce',
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
    launchOptions: win ? { channel: 'msedge' } : {},
  },
})
