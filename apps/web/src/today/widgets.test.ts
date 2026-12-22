import {describe, expect, it, vi} from 'vitest';
import {appCardsFromApi, personalWidgetId} from '../shell/data';
import {createPersonalWidgetsApiClient, WidgetError, widgetFromApi} from './widgets';

const id = '018f0000-0000-7000-9000-000000000001';
const widget = {id, app_id: 'p.x:jobs', kind: 'count', label: 'Mine', query: 'SELECT COUNT() FROM p.x:job', fields: [], compare: null, created_at: '2026-12-22T10:00:00Z', updated_at: '2026-12-22T10:00:00Z'};
const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

describe('the member\'s own widgets over HTTP (ADR 0048 §5)', () => {
  it('lists, makes, changes and deletes on the app\'s widgets path, uncached', async () => {
    const fetcher = vi.fn(async (_url: string, init?: RequestInit) => (init?.method === 'DELETE' ? json(204) : init?.method ? json(init.method === 'POST' ? 201 : 200, widget) : json(200, {widgets: [widget, {kind: 'chart'}]})));
    const client = createPersonalWidgetsApiClient('ws 1', fetcher as unknown as typeof fetch);
    expect(await client.list('p.x:jobs')).toEqual([{id, kind: 'count', label: 'Mine', query: 'SELECT COUNT() FROM p.x:job', fields: [], compare: null}]);
    const input = {kind: 'count' as const, label: 'Mine', query: 'SELECT COUNT() FROM p.x:job', fields: [], compare: null};
    await client.create('p.x:jobs', input);
    await client.update('p.x:jobs', id, input);
    await client.remove('p.x:jobs', id);
    const calls = fetcher.mock.calls.map(([url, init]) => [init?.method ?? 'GET', url, init?.cache]);
    expect(calls).toEqual([
      ['GET', '/api/v1/workspaces/ws%201/apps/p.x%3Ajobs/widgets', 'no-store'],
      ['POST', '/api/v1/workspaces/ws%201/apps/p.x%3Ajobs/widgets', 'no-store'],
      ['PUT', `/api/v1/workspaces/ws%201/apps/p.x%3Ajobs/widgets/${id}`, 'no-store'],
      ['DELETE', `/api/v1/workspaces/ws%201/apps/p.x%3Ajobs/widgets/${id}`, 'no-store'],
    ]);
    expect(JSON.parse(String(fetcher.mock.calls[1]?.[1]?.body))).toEqual(input);
  });

  it('tells each failure apart by its stable code', async () => {
    const failing = (response: Response) => createPersonalWidgetsApiClient('ws1', vi.fn(async () => response) as unknown as typeof fetch);
    const input = {kind: 'count' as const, label: 'x', query: 'q', fields: [], compare: null};
    const reason = (promise: Promise<unknown>) => promise.then(() => 'none', error => (error instanceof WidgetError ? error.reason : 'other'));
    expect(await reason(failing(json(400, {code: 'validation.failed', errors: [{code: 'dashboards.widget_unusable'}]})).create('a', input))).toBe('unusable');
    expect(await reason(failing(json(400, {code: 'validation.failed', errors: [{code: 'dashboards.widget_invalid'}]})).create('a', input))).toBe('invalid');
    expect(await reason(failing(json(409, {code: 'dashboards.widgets_limit_reached'})).create('a', input))).toBe('limit');
    expect(await reason(failing(json(404, {code: 'resource.unavailable'})).remove('a', id))).toBe('missing');
    expect(await reason(failing(json(403, {code: 'sync.server_only'})).list('a'))).toBe('server_only');
    expect(await reason(failing(json(500)).list('a'))).toBe('unavailable');
    expect(await reason(createPersonalWidgetsApiClient('ws1', vi.fn(async () => { throw new TypeError('offline'); }) as unknown as typeof fetch).list('a'))).toBe('unavailable');
  });

  it('reads a widget as inert data, dropping one of another shape', () => {
    expect(widgetFromApi({...widget, kind: 'chart'})).toBeUndefined();
    expect(widgetFromApi({...widget, label: ''})).toBeUndefined();
    expect(widgetFromApi({...widget, compare: {query: 'q', label: 'x'.repeat(41)}})?.compare).toBeNull();
    expect(widgetFromApi({...widget, fields: ['a', 2, 'b', 'c', 'd']})?.fields).toEqual(['a', 'b', 'c']);
  });
});

describe('a widget of the member\'s own among the app\'s cards', () => {
  it('is marked personal, and unavailable when the host says so, only with a widget id', () => {
    const cards = appCardsFromApi([
      {id: `@widget:${id}`, plugin: 'p.x', label: 'Mine', presentation: 'count', route: null, personal: true},
      {id: '@widget:018f0000-0000-7000-9000-000000000002', plugin: 'p.x', label: 'Gone', presentation: 'list', route: null, personal: true, available: false},
      {id: 'p.x:card', plugin: 'p.x', label: 'Theirs', presentation: 'count', route: null, personal: true, available: false},
    ]);
    expect(cards.map(card => [card.label, card.personal, card.available])).toEqual([['Mine', true, undefined], ['Gone', true, false], ['Theirs', undefined, undefined]]);
    expect(personalWidgetId(`@widget:${id}`)).toBe(id);
    expect(personalWidgetId('@widget:../x')).toBeUndefined();
  });
});
