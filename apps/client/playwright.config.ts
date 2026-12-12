import { defineConfig } from '@playwright/test'
const win = process.platform === 'win32'
export default defineConfig({
  testDir: 'tests',
  timeout: 40_000,
  expect: { timeout: 6500 },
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
