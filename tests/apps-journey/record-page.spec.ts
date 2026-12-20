import {expect, test, type Page} from '@playwright/test';
import {workspaces} from './apps-api';

// A record page at desktop width and at 390 points wide: nothing scrolls
// sideways, by day and at night (ADR 0047, slice 2). A visit with a five-step
// path and Edit, Archive and Delete is the widest record page there is.

const object = 'platform.fieldservice:visit';
const field = (api_name: string, label: string, field_type: string, extra: Record<string, unknown> = {}) => ({api_name, label, description: null, field_type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], reference_object: null, delete_behaviour: null, version: 1, access: {read: true, edit: true}, ...extra});
const status = (value: string, label: string, extra: Record<string, unknown> = {}) => ({value, label, active: true, default: false, ...extra});
const visit = {
  api_name: object, label: 'Visit', plural_label: 'Visits', description: null, origin: 'plugin', key_prefix: 'vis', name_label: 'Title', in_navigation: true, sharing_model: 'private', path_field: 'platform.fieldservice:status', version: 1,
  access: {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true},
  fields: [
    field('platform.fieldservice:scheduled_start', 'Scheduled start', 'date_time'),
    field('platform.fieldservice:status', 'Status', 'picklist', {options: [status('scheduled', 'Scheduled', {default: true}), status('on_the_way', 'On the way'), status('in_progress', 'In progress'), status('done', 'Done', {outcome: 'positive'}), status('cancelled', 'Cancelled', {outcome: 'negative'})]}),
    field('platform.fieldservice:address', 'Address', 'address'),
  ],
};
const member = {id: 'local-user', name: 'Hannah Carter'};
const record = {
  id: 'vis0000000000001', name: 'Leak check, Ferreira', owner: member, created_at: '2026-12-20T07:00:00Z', created_by: member, updated_at: '2026-12-20T07:30:00Z', updated_by: member, version: 2, is_deleted: false,
  access: {read: true, edit: true, delete: true, share: true, transfer: true},
  'platform.fieldservice:scheduled_start': '2026-12-20T10:00:00Z', 'platform.fieldservice:status': 'on_the_way',
  'platform.fieldservice:address': {line1: 'Rua das Flores 42', locality: 'Lisboa', postcode: '1200-195', country: 'PT'},
};

const visits = {id: `objects.${object}`, label: 'Visits', route: `/o/${object}`, icon: 'cube', order: 1};

async function stubRecordApi(page: Page) {
  await page.route('**/api/v1/**', async route => {
    const path = decodeURIComponent(new URL(route.request().url()).pathname);
    const json = (body: unknown, status = 200) => route.fulfill({status, json: body});
    if (path === '/api/v1/workspaces') return json({data: workspaces});
    if (path === '/api/v1/me') return json({user: {id: member.id, display_name: member.name}});
    if (path.endsWith('/ui/contributions')) return json({permissions: [], revision: 'record-page', navigation: [visits], apps: [{id: 'platform.fieldservice:jobs', label: 'Jobs', icon: 'jobs', items: [{...visits, kind: 'object', object}]}]});
    if (path.endsWith('/objects')) return json({data: [visit], can_manage: false});
    if (path.endsWith(`/objects/${object}`)) return json(visit);
    if (path.endsWith(`/records/${record.id}`)) return json(record);
    if (path.endsWith('/related')) return json({data: []});
    if (path.endsWith('/timeline')) return json({sources: 0, open: [], past: [], next_cursor: null, actions: []});
    if (path.endsWith('/sharing')) return json({owner: member, version: 2, access: record.access, shares: []});
    return json({status: 404, code: 'resource.unavailable', detail: 'the requested resource is unavailable'}, 404);
  });
}

for (const colorScheme of ['light', 'dark'] as const) {
  test(`a record page fits the screen (${colorScheme})`, async ({page}) => {
    await page.emulateMedia({colorScheme});
    await stubRecordApi(page);
    await page.goto(`/o/${object}/${record.id}`);
    await expect(page.getByRole('heading', {level: 1, name: record.name})).toBeVisible();
    await expect(page.getByRole('navigation', {name: /status path/})).toBeVisible();
    const widths = await page.evaluate(() => ({page: document.documentElement.scrollWidth, screen: window.innerWidth}));
    expect(widths.page).toBeLessThanOrEqual(widths.screen);
    // The bundled type is wider than the system font: the top bar's search
    // still ends before New and the account menu begin.
    if ((page.viewportSize()?.width ?? 0) > 390) await page.setViewportSize({width: 1280, height: 800});
    const search = await page.locator('.global-search').boundingBox();
    const actions = await page.locator('.topbar-actions').boundingBox();
    if (search && actions && search.width > 0) expect(search.x + search.width).toBeLessThanOrEqual(actions.x);
  });
}
