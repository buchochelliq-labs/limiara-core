import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {expect, test, type Page} from '@playwright/test';
import {workspaces} from './apps-api';

// Settings → Appearance (ADR 0047 §8), at desktop width and at 390 points
// wide: a theme a plugin offers applies at once, stays through a reload on
// this device, and Original comes back with the workspace default.

const original = JSON.parse(readFileSync(join(process.cwd(), 'fixtures/themes/original.json'), 'utf8')) as Record<string, unknown> & {light: Record<string, string>};
const tuga = {...original, id: 'platform.themes:tuga', plugin: 'platform.themes', name: 'tuga', label: 'Tuga', description: 'Green and red, with gold', type: {display: 'rubik', text: 'rubik', display_weight: 800}, light: {...original.light, primary: '#006b3c', rail: '#006b3c'}};

async function stub(page: Page) {
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (path.endsWith('/ui/contributions')) return route.fulfill({json: {permissions: [], revision: 'appearance', navigation: [{id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 1}], apps: [], themes: {default: 'original', offered: [tuga]}}});
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });
}

const primary = (page: Page) => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--theme-primary').trim());

test('a member picks a theme and it stays on this device', async ({page}) => {
  await page.emulateMedia({colorScheme: 'light'});
  await stub(page);
  await page.goto('/settings');
  await page.getByRole('link', {name: /Appearance/}).click();
  await expect(page.getByRole('heading', {level: 1, name: 'Appearance'})).toBeVisible();
  await expect(page.getByRole('radio', {name: /Original/})).toBeChecked();
  expect(await primary(page)).toBe('#0b4f3a');

  await page.getByRole('radio', {name: /Tuga/}).check();
  await expect.poll(() => primary(page)).toBe('#006b3c');
  await page.reload();
  await expect(page.getByRole('radio', {name: /Tuga/})).toBeChecked();
  await expect.poll(() => primary(page)).toBe('#006b3c');

  await page.getByRole('radio', {name: 'Dark'}).check();
  await expect.poll(() => primary(page)).toBe('#f8e3b8');
  expect(await page.evaluate(() => getComputedStyle(document.documentElement).colorScheme)).toBe('dark');

  await page.getByRole('radio', {name: /Original/}).check();
  await page.getByRole('radio', {name: 'Use device setting'}).check();
  await expect.poll(() => primary(page)).toBe('#0b4f3a');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});
