import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {expect, test, type Page} from '@playwright/test';
import {workspaces} from './apps-api';

// Settings → Appearance (ADR 0047 §8), at desktop width and at 390 points
// wide: a theme a plugin offers applies at once, stays through a reload on
// this device, and Original comes back with the workspace default.

const original = JSON.parse(readFileSync(join(process.cwd(), 'fixtures/themes/original.json'), 'utf8')) as Record<string, unknown> & {light: Record<string, string>};
const tuga = {...original, id: 'platform.themes:tuga', plugin: 'platform.themes', name: 'tuga', label: 'Tuga', description: 'Green and red, with gold', type: {display: 'rubik', text: 'rubik', display_weight: 800}, light: {...original.light, primary: '#006b3c', rail: '#006b3c'}};

/** What the workspace keeps for the member, shared by the browsers of one test. */
type Kept = {appearance?: {theme: string | null; mode: string}; failing?: boolean};

async function stub(page: Page, kept: Kept = {}) {
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith('/me/appearance')) {
      if (kept.failing) return route.fulfill({status: 503, json: {status: 503, code: 'platform.unavailable', detail: 'the platform is unavailable'}});
      if (route.request().method() === 'PUT') kept.appearance = route.request().postDataJSON() as Kept['appearance'];
      return route.fulfill({json: kept.appearance ? {chosen: true, ...kept.appearance} : {chosen: false, theme: null, mode: 'system'}});
    }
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

test('the choice is saved to the workspace, and another browser follows it until it chooses', async ({page, browser}) => {
  const kept: Kept = {};
  await page.emulateMedia({colorScheme: 'light'});
  await stub(page, kept);
  await page.goto('/settings/appearance');
  await expect(page.getByText('Your choice is saved to your workspace and kept in this browser.')).toBeVisible();
  await page.getByRole('radio', {name: /Tuga/}).check();
  await expect(page.getByRole('status').filter({hasText: 'Saved to your workspace.'})).toBeVisible();
  expect(kept.appearance).toEqual({theme: 'platform.themes:tuga', mode: 'system'});

  // A second browser, where nothing was chosen, follows the workspace's copy.
  const context = await browser.newContext({colorScheme: 'light', baseURL: new URL(page.url()).origin});
  const other = await context.newPage();
  await stub(other, kept);
  await other.goto('/settings/appearance');
  await expect(other.getByRole('radio', {name: /Tuga/})).toBeChecked();
  await expect.poll(() => primary(other)).toBe('#006b3c');

  // Once it chooses, its own choice wins there, and the workspace's copy follows.
  await other.getByRole('radio', {name: 'Dark'}).check();
  await expect(other.getByRole('status').filter({hasText: 'Saved to your workspace.'})).toBeVisible();
  await page.getByRole('radio', {name: /Original/}).check();
  await expect.poll(() => kept.appearance?.theme).toBe(null);
  await other.reload();
  await expect(other.getByRole('radio', {name: /Tuga/})).toBeChecked();
  await expect(other.getByRole('radio', {name: 'Dark'})).toBeChecked();
  await context.close();
});

test('a choice that cannot be saved to the workspace still applies here, and can be tried again', async ({page}) => {
  const kept: Kept = {failing: true};
  await page.emulateMedia({colorScheme: 'light'});
  await stub(page, kept);
  await page.goto('/settings/appearance');
  await page.getByRole('radio', {name: /Tuga/}).check();
  await expect.poll(() => primary(page)).toBe('#006b3c');
  const alert = page.getByRole('alert').filter({hasText: 'we couldn’t save it to your workspace'});
  await expect(alert).toBeVisible();
  kept.failing = false;
  await alert.getByRole('button', {name: 'Try again'}).click();
  await expect(alert).toBeHidden();
  await expect(page.getByRole('status').filter({hasText: 'Saved to your workspace.'})).toBeVisible();
  expect(kept.appearance).toEqual({theme: 'platform.themes:tuga', mode: 'system'});
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test('a theme with fully rounded controls rounds its buttons, not its panels', async ({page}) => {
  // Mãe's shape: pill controls and 20px cards. A panel that took the
  // control's corner was drawn as an oval.
  const mae = {...tuga, id: 'platform.themes:mae', name: 'mae', label: 'Mãe', description: 'Plum and lilac', shape: {control: 'full', card: 20, hero: 28}};
  await page.emulateMedia({colorScheme: 'light'});
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith('/me/appearance')) return route.fulfill({json: {chosen: true, theme: 'platform.themes:mae', mode: 'light'}});
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (path.endsWith('/ui/contributions')) return route.fulfill({json: {permissions: [], revision: 'mae', navigation: [{id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 1}], apps: [], themes: {default: 'original', offered: [mae]}}});
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });
  await page.goto('/settings/appearance');
  await expect(page.getByRole('radio', {name: /Mãe/})).toBeChecked();
  const corner = (selector: string) => page.locator(selector).first().evaluate(element => Number.parseFloat(getComputedStyle(element).borderTopLeftRadius));
  // The theme fieldset is a panel, taller than it is a pill.
  await expect.poll(() => corner('.appearance-settings fieldset')).toBe(20);
  expect(await corner('.settings-links a, .appearance-settings fieldset')).toBe(20);
  // The search field in the top bar (desktop) or the menu button (phone) is a control.
  expect(await corner('.global-search:visible, .mobile-menu-button:visible')).toBe(999);
});

test('an administrator sets the workspace default, and members without the permission are not offered it', async ({page}) => {
  // The workspace's settings and what its contributions say, as a server keeps them.
  const kept = {defaultTheme: null as string | null, version: 2, permissions: [] as string[]};
  await page.emulateMedia({colorScheme: 'light'});
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    const settings = () => ({time_zone: null, effective_time_zone: 'UTC', default_theme: kept.defaultTheme, version: kept.version, updated_at: null, updated_by: null});
    if (path.endsWith('/objects/workspace-settings')) {
      if (route.request().method() !== 'PUT') return route.fulfill({json: settings()});
      if (!kept.permissions.includes('workspace.settings.manage')) return route.fulfill({status: 403, json: {status: 403, code: 'auth.permission_denied', detail: 'permission denied'}});
      const change = route.request().postDataJSON() as {default_theme: string | null; expected_version: number; time_zone?: unknown};
      // The page changes the default theme only, never the time zone.
      if ('time_zone' in change) return route.fulfill({status: 400, json: {status: 400, code: 'validation.failed'}});
      if (change.expected_version !== kept.version) return route.fulfill({status: 409, json: {status: 409, code: 'records.version_conflict'}});
      kept.defaultTheme = change.default_theme;
      kept.version += 1;
      return route.fulfill({json: settings()});
    }
    if (path.endsWith('/me/appearance')) return route.fulfill({json: {chosen: false, theme: null, mode: 'system'}});
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (path.endsWith('/ui/contributions')) return route.fulfill({json: {permissions: kept.permissions, revision: `default-${kept.version}-${kept.permissions.length}`, navigation: [{id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 1}], apps: [], themes: {default: kept.defaultTheme ?? 'original', offered: [tuga]}}});
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });

  // A member: the page has no workspace default section.
  await page.goto('/settings/appearance');
  await expect(page.getByRole('heading', {level: 1, name: 'Appearance'})).toBeVisible();
  await expect(page.getByRole('heading', {name: 'Workspace default'})).toHaveCount(0);

  // An administrator: Original is the default; they choose Tuga.
  kept.permissions = ['workspace.settings.manage'];
  await page.reload();
  await expect(page.getByRole('heading', {level: 2, name: 'Workspace default'})).toBeVisible();
  const field = page.getByLabel('Default theme');
  await expect(field).toHaveValue('');
  expect(await primary(page)).toBe('#0b4f3a');
  await field.selectOption({label: 'Tuga'});
  await page.getByRole('button', {name: 'Save'}).click();
  await expect(page.getByRole('status').filter({hasText: 'is now the workspace default.'})).toContainText('Tuga');
  expect(kept.defaultTheme).toBe('platform.themes:tuga');

  // The shell reads its themes again: this member has not chosen, so they
  // now see Tuga, and the first choice is Tuga as the workspace default.
  await expect.poll(() => primary(page)).toBe('#006b3c');
  await expect(page.getByRole('radio', {name: /Tuga.*Workspace default/})).toBeChecked();
  // Reading them again rebuilds the page; it still says what was saved.
  await expect(page.getByRole('status').filter({hasText: 'is now the workspace default.'})).toContainText('Tuga');
  await expect(page.getByLabel('Default theme')).toHaveValue('platform.themes:tuga');
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test('density scales spacing, and never a touch target', async ({page}) => {
  // The same theme three times, at each density.
  const at = (density: string) => ({...tuga, id: `platform.themes:${density}`, name: density, label: density, density});
  await page.emulateMedia({colorScheme: 'light'});
  await page.route('**/api/v1/**', async route => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith('/me/appearance')) return route.fulfill({json: {chosen: false, theme: null, mode: 'system'}});
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (path.endsWith('/ui/contributions')) return route.fulfill({json: {permissions: [], revision: 'density', navigation: [{id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 1}], apps: [], themes: {default: 'original', offered: [at('compact'), at('comfortable'), at('spacious')]}}});
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });
  await page.goto('/settings/appearance');
  const measure = () => page.evaluate(() => {
    const fieldset = document.querySelector('.appearance-settings fieldset');
    const radio = document.querySelector('.appearance__option');
    const text = document.querySelector('.appearance__name');
    const topbar = document.querySelector('.shell-topbar');
    const canvas = document.querySelector('.content-canvas');
    return {
      // The top bar and the page margins keep their spacing at every density.
      topbar: topbar ? getComputedStyle(topbar).paddingInlineStart + ' ' + getComputedStyle(topbar).columnGap : '',
      margin: canvas ? getComputedStyle(canvas).paddingInlineStart + ' ' + getComputedStyle(canvas).paddingTop : '',
      padding: fieldset ? Number.parseFloat(getComputedStyle(fieldset).paddingTop) : NaN,
      target: radio ? radio.getBoundingClientRect().height : NaN,
      text: text ? Number.parseFloat(getComputedStyle(text).fontSize) : NaN,
    };
  });
  const seen: Record<string, {topbar: string; margin: string; padding: number; target: number; text: number}> = {};
  for (const density of ['compact', 'comfortable', 'spacious']) {
    await page.getByRole('radio', {name: new RegExp(`^${density}`)}).check();
    await expect.poll(async () => (await measure()).padding).toBeGreaterThan(0);
    await page.waitForTimeout(200);
    seen[density] = await measure();
  }
  // Original's 16px padding, scaled.
  expect(seen.compact.padding).toBeCloseTo(12.8, 0);
  expect(seen.comfortable.padding).toBeCloseTo(16, 0);
  expect(seen.spacious.padding).toBeCloseTo(20, 0);
  // Text keeps the host's size, and a target never goes below 44px.
  expect(new Set(Object.values(seen).map(value => value.text)).size).toBe(1);
  expect(new Set(Object.values(seen).map(value => value.topbar)).size, JSON.stringify(seen)).toBe(1);
  expect(new Set(Object.values(seen).map(value => value.margin)).size, JSON.stringify(seen)).toBe(1);
  for (const value of Object.values(seen)) expect(value.target).toBeGreaterThanOrEqual(44);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});
