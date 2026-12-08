import {defineConfig} from '@playwright/test';

// The apps journey (ADR 0041 §6, #365): the switcher, the rail, defaults and
// deep links at desktop width and at 390 points wide, against the Vite server
// with the shell API answered by fixtures. `PLAYWRIGHT_CHROMIUM_EXECUTABLE`
// points at a local Chromium where Playwright's own cannot be downloaded.
const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE || undefined;

export default defineConfig({
  testDir: './tests/apps-journey',
  outputDir: './test-results/apps-journey',
  reporter: process.env.CI ? [['github'], ['html', {open: 'never', outputFolder: 'playwright-report/apps-journey'}]] : 'list',
  retries: process.env.CI ? 1 : 0,
  workers: 1,
  use: {
    baseURL: 'http://127.0.0.1:4177',
    browserName: 'chromium',
    colorScheme: 'light',
    locale: 'en-GB',
    trace: 'retain-on-failure',
    launchOptions: executablePath ? {executablePath} : {},
  },
  projects: [
    {name: 'desktop', use: {viewport: {width: 1440, height: 900}}},
    {name: 'phone', use: {viewport: {width: 390, height: 844}, hasTouch: true}},
  ],
});
