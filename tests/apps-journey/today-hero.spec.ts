import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {expect, test, type Page} from '@playwright/test';
import {workspaces} from './apps-api';

// The next visit is the hero of Today (ADR 0047 §2): the one card drawn in
// the theme's hero colours and corner, with Directions as its strongest
// button. Every pair inside it meets the contrast the validator checks.

const original = JSON.parse(readFileSync(join(process.cwd(), 'fixtures/themes/original.json'), 'utf8')) as Record<string, unknown> & {light: Record<string, string>; dark: Record<string, string>};
const tuga = {
  ...original, id: 'platform.themes:tuga', plugin: 'platform.themes', name: 'tuga', label: 'Tuga',
  shape: {control: 12, card: 14, hero: 20},
  light: {...original.light, hero: '#c8102e', on_hero: '#ffffff', primary: '#006b3c'},
  dark: {...original.dark, hero: '#a50e25', on_hero: '#ffffff'},
};
const visits = {id: 'objects.platform.fieldservice:visit', kind: 'object', label: 'Visits', route: '/o/platform.fieldservice:visit', object: 'platform.fieldservice:visit'};
const card = (name: string, presentation: string, label: string) => ({id: `platform.fieldservice:${name}`, plugin: 'platform.fieldservice', label, presentation, route: '/o/platform.fieldservice:visit'});
const jobs = {id: 'platform.fieldservice:jobs', label: 'Jobs', icon: 'jobs', items: [visits], cards: [card('next_visit', 'next', 'Next visit'), card('done_today', 'count', 'Done today')]};
const lisbon = {line1: 'Rua das Flores 42', locality: 'Lisboa', postcode: '1200-195', country: 'PT'};

async function stub(page: Page, next: 'visit' | 'none' | 'fail' = 'visit') {
  await page.route('**/api/v1/**', async route => {
    const path = decodeURIComponent(new URL(route.request().url()).pathname);
    if (path === '/api/v1/workspaces') return route.fulfill({json: {data: workspaces}});
    if (path === '/api/v1/me') return route.fulfill({json: {user: {id: 'local-user', display_name: 'Hannah Carter'}}});
    if (path.endsWith('/me/appearance')) return route.fulfill({json: {chosen: true, theme: 'platform.themes:tuga', mode: 'system'}});
    if (path.endsWith('/ui/contributions')) return route.fulfill({json: {permissions: [], revision: 'hero', navigation: [{id: visits.id, label: 'Visits', route: visits.route, icon: 'cube', order: 1}], apps: [jobs], themes: {default: 'original', offered: [tuga]}}});
    if (path.endsWith('/dashboard-cards/platform.fieldservice:next_visit')) {
      if (next === 'fail') return route.fulfill({status: 503, json: {status: 503, code: 'platform.unavailable'}});
      return route.fulfill({json: {presentation: 'next', record: next === 'none' ? null : {id: 'vis1', name: 'Leak check, Ferreira', route: '/o/platform.fieldservice:visit/vis1', fields: [{key: 'platform.fieldservice:scheduled_start', label: 'Start', value: '2026-12-21T10:00:00Z'}, {key: 'platform.fieldservice:status', label: 'Status', value: 'on_the_way'}], address: lisbon}}});
    }
    if (path.endsWith('/dashboard-cards/platform.fieldservice:done_today')) return route.fulfill({json: {presentation: 'count', count: 3}});
    return route.fulfill({status: 404, json: {status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}});
  });
}

/** Colours as the browser computes them, and the WCAG contrast between two. */
const look = (page: Page) => page.evaluate(() => {
  const rgb = (value: string) => (value.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number);
  const lum = (value: string) => {
    const [r, g, b] = rgb(value).map(channel => { const c = channel / 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
    return 0.2126 * (r ?? 0) + 0.7152 * (g ?? 0) + 0.0722 * (b ?? 0);
  };
  const ratio = (a: string, b: string) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return ((x ?? 0) + 0.05) / ((y ?? 0) + 0.05); };
  const style = (selector: string) => { const element = document.querySelector(selector); return element ? getComputedStyle(element) : null; };
  const hero = style('.today-card--next');
  const other = style('.today-card:not(.today-card--next)');
  const fill = hero?.backgroundColor ?? '';
  const pairs: Record<string, number> = {};
  for (const [name, selector, on] of [
    ['heading', '.today-card--next .today-card__title a', null],
    ['name', '.today-next__name a', null],
    ['address', '.today-next__address', null],
    // The start time and status beside the name: label and value.
    ['field label', '.today-card--next .today-fields dt', null],
    ['field value', '.today-card--next .today-fields dd', null],
    ['empty', '.today-card--next .today-card__empty', null],
    ['error', '.today-card--next .today-card__error p', null],
    ['directions', '.today-card--next .ui-button--primary', 'self'],
    ['maps', '.today-card--next .ui-button--secondary', null],
  ] as const) {
    const s = style(selector);
    if (s) pairs[name] = ratio(s.color, on === 'self' ? s.backgroundColor : fill);
  }
  return {
    fill, text: hero?.color ?? '', radius: hero?.borderTopLeftRadius ?? '', otherFill: other?.backgroundColor ?? '',
    directionsFill: style('.today-card--next .ui-button--primary')?.backgroundColor ?? '',
    pairs,
    overflow: document.documentElement.scrollWidth > window.innerWidth,
  };
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the next visit is the hero of Today (${scheme})`, async ({page}) => {
    await page.emulateMedia({colorScheme: scheme});
    await stub(page);
    await page.goto('/');
    await expect(page.getByRole('link', {name: 'Leak check, Ferreira'})).toBeVisible();
    await expect.poll(async () => (await look(page)).fill).toBe(scheme === 'light' ? 'rgb(200, 16, 46)' : 'rgb(165, 14, 37)');
    const seen = await look(page);
    expect(seen.text).toBe('rgb(255, 255, 255)');
    expect(seen.radius).toBe('20px');
    // The other cards stay plain.
    expect(seen.otherFill).not.toBe(seen.fill);
    // Directions is the strongest button: the hero's text colour as its fill.
    expect(seen.directionsFill).toBe('rgb(255, 255, 255)');
    for (const [name, value] of Object.entries(seen.pairs)) expect(value, name).toBeGreaterThanOrEqual(4.5);
    expect(Object.keys(seen.pairs)).toEqual(expect.arrayContaining(['heading', 'name', 'address', 'field label', 'field value', 'directions', 'maps']));
    expect(seen.overflow).toBe(false);

    // The focus ring is the hero's text colour, so it shows on the hero.
    await page.getByRole('link', {name: /Directions/}).focus();
    const ring = await page.evaluate(() => getComputedStyle(document.activeElement as Element).boxShadow);
    expect(ring).toContain('rgb(255, 255, 255)');
  });
}

test('the hero keeps its colours with no next visit, and when it fails', async ({page}) => {
  await page.emulateMedia({colorScheme: 'light'});
  await stub(page, 'none');
  await page.goto('/');
  await expect(page.locator('.today-card--next .today-card__empty')).toBeVisible();
  let seen = await look(page);
  expect(seen.fill).toBe('rgb(200, 16, 46)');
  expect(seen.pairs.empty).toBeGreaterThanOrEqual(4.5);

  await page.unroute('**/api/v1/**');
  await stub(page, 'fail');
  await page.reload();
  await expect(page.locator('.today-card--next .today-card__error')).toBeVisible();
  seen = await look(page);
  expect(seen.pairs.error).toBeGreaterThanOrEqual(4.5);
});
