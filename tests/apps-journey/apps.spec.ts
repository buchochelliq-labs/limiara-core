import {expect, test, type Page} from '@playwright/test';
import {stubAppsApi, workspaces} from './apps-api';

// Apps (ADR 0041 §6, #365) at desktop width and at 390 points wide: the
// switcher, the rail and drawer, the home, defaults kept on this device, deep
// links, and the loading, empty and denied states.

const phone = (page: Page) => (page.viewportSize()?.width ?? 1440) <= 390;
// Labels inside a message are isolated from the text around them (ADR 0042 §9).
const board = /^\u2068?Opportunities\u2069? board/;
const defaultKey = `limiara.apps.default.${workspaces[0]?.id}.local-user`;

async function openNavigation(page: Page) {
  if (phone(page)) await page.getByRole('button', {name: 'Open navigation'}).click();
}

test('the Sales app opens with its items, and its name in the top bar and on its home', async ({page}) => {
  await stubAppsApi(page, 'sales');
  await page.goto('/');
  await expect(page.locator('.page-header__breadcrumb')).toHaveText('Sales');
  await expect(page.getByRole('heading', {level: 2, name: 'In Sales'})).toBeVisible();
  const home = page.locator('.home-apps');
  for (const item of [/^Leads/, /^Opportunities/, board, /^Open pipeline by stage/, /^Reports/]) {
    await expect(home.getByRole('link', {name: item}).first()).toBeVisible();
  }
  if (phone(page)) {
    await expect(page.locator('.shell-topbar .app-switcher__button')).toBeHidden();
    await openNavigation(page);
    const drawer = page.getByRole('dialog', {name: 'Navigation menu'});
    await expect(drawer.getByRole('heading', {name: 'Apps'})).toBeVisible();
    await expect(drawer.locator('.app-switcher__app[aria-current="true"]')).toContainText('Sales');
    await expect(drawer.locator('.mobile-nav__app')).toHaveText('Sales');
    await expect(drawer.getByRole('link', {name: board})).toBeVisible();
    // People and Organisations are in no app, so "All features" keeps them reachable.
    await drawer.getByRole('button', {name: /All features/}).click();
    await openNavigation(page);
    await expect(page.getByRole('dialog', {name: 'Navigation menu'}).getByRole('link', {name: 'People'})).toBeVisible();
  } else {
    const switcher = page.getByRole('button', {name: 'Sales: switch app'});
    await expect(switcher).toHaveAttribute('aria-haspopup', 'menu');
    const rail = page.getByRole('navigation', {name: 'Primary navigation'}).first();
    await expect(rail.getByRole('link', {name: board})).toBeVisible();
    await expect(rail.getByRole('link', {name: 'People'})).toHaveCount(0);
  }
});

test('the switcher works from the keyboard and keeps a default on this device', async ({page}) => {
  test.skip(phone(page), 'the switcher is in the drawer on phones');
  await stubAppsApi(page, 'sales');
  await page.goto('/');
  const switcher = page.getByRole('button', {name: 'Sales: switch app'});
  await switcher.focus();
  await page.keyboard.press('ArrowDown');
  const menu = page.getByRole('menu', {name: 'Apps'});
  await expect(menu).toBeVisible();
  await expect(menu.getByRole('menuitemradio', {name: /Sales/})).toBeFocused();
  await expect(menu.getByRole('menuitemradio', {name: /Sales/})).toHaveAttribute('aria-checked', 'true');
  await expect(menu.getByRole('menuitemradio', {name: /Sales/})).toContainText('Current');
  await expect(menu.getByRole('menuitemradio', {name: /Sales/})).toContainText('Your default');
  await page.keyboard.press('ArrowDown');
  await expect(menu.getByRole('menuitemradio', {name: /All features/})).toBeFocused();
  await expect(menu.getByRole('menuitem', {name: 'Make All features my default'})).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  await expect(switcher).toBeFocused();

  // Make "All features" the default; it opens first from now on.
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect(menu.getByRole('menuitem', {name: 'Make All features my default'})).toBeFocused();
  await page.keyboard.press('Enter');
  expect(await page.evaluate(key => window.localStorage.getItem(key), defaultKey)).toBe('all-features');
  await page.reload();
  await expect(page.getByRole('button', {name: 'All features: switch app'})).toBeVisible();

  // A deep link to an object only Sales has opens in Sales, for this visit only.
  await page.goto('/o/platform.sales:opportunity?view=board');
  await expect(page.getByRole('button', {name: 'Sales: switch app'})).toBeVisible();
  await expect(page.getByRole('navigation', {name: 'Primary navigation'}).first().getByRole('link', {name: board})).toHaveAttribute('aria-current', 'page');
  expect(await page.evaluate(key => window.localStorage.getItem(key), defaultKey)).toBe('all-features');
});

test('opens in the app the host sends first, lists its customers, and in another once chosen in Settings', async ({page}) => {
  await stubAppsApi(page, 'jobs');
  await page.goto('/');
  await expect(page.locator('.page-header__breadcrumb')).toHaveText('Jobs');
  if (phone(page)) {
    // The bar keeps the work; the calendar and the customers are under More.
    const bar = page.getByRole('navigation', {name: 'Tab bar'});
    await expect(bar.getByRole('link')).toHaveText(['Today', 'Requests', 'Jobs', 'Visits', 'More']);
    await bar.getByRole('link', {name: 'More'}).click();
    const areas = page.getByRole('region', {name: 'Areas'});
    await expect(areas.getByRole('link')).toHaveText([/calendar/, 'People', 'Organisations']);
  } else {
    await expect(page.getByRole('navigation', {name: 'Primary navigation'}).first().getByRole('link', {name: 'People'})).toBeVisible();
  }

  await page.goto('/settings');
  await page.getByRole('link', {name: /^Open the app in/}).click();
  const group = page.getByRole('group', {name: 'App to open first'});
  await expect(group.getByRole('radio', {name: /Jobs/})).toBeChecked();
  await expect(group.getByRole('radio', {name: /Jobs/})).toHaveAccessibleName(/Default/);
  await group.getByRole('radio', {name: 'Sales'}).check();
  await expect(page.getByText(/Sales\u2069? will open first\./)).toBeVisible();
  await page.goto('/');
  await expect(page.locator('.page-header__breadcrumb')).toHaveText('Sales');
});

test('a member without read on opportunities sees neither them nor their report', async ({page}) => {
  await stubAppsApi(page, 'leads-only');
  await page.goto('/');
  await expect(page.locator('.page-header__breadcrumb')).toHaveText('Sales');
  const home = page.locator('.home-apps');
  await expect(home.getByRole('link', {name: /^Leads/})).toBeVisible();
  await expect(home.getByText('Opportunities')).toHaveCount(0);
  await expect(home.getByText('Open pipeline by stage')).toHaveCount(0);
});

test('a workspace without apps keeps the shell as it was', async ({page}) => {
  await stubAppsApi(page, 'no-apps');
  await page.goto('/');
  await expect(page.locator('.app-switcher')).toHaveCount(0);
  await expect(page.getByRole('heading', {level: 2, name: 'Your features'})).toBeVisible();
});

test('loading, empty and denied states offer no app', async ({page}) => {
  await stubAppsApi(page, 'sales', {delayContributions: 1500});
  await page.goto('/');
  await expect(page.getByRole('heading', {level: 1, name: 'Loading workspace'})).toBeVisible();
  await expect(page.locator('.app-switcher')).toHaveCount(0);
  await expect(page.locator('.page-header__breadcrumb')).toHaveText('Sales');

  await page.unrouteAll();
  await stubAppsApi(page, 'nothing');
  await page.goto('/');
  await expect(page.getByText('No features enabled').first()).toBeVisible();
  await expect(page.locator('.app-switcher')).toHaveCount(0);

  await page.unrouteAll();
  await stubAppsApi(page, 'denied');
  await page.goto('/');
  await expect(page.getByText('Workspace access is limited')).toBeVisible();
  await expect(page.locator('.app-switcher')).toHaveCount(0);
});
