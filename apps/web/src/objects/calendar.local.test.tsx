// @vitest-environment happy-dom
// The calendar in a local workspace on a device (#357): the web app talks
// to the device's command bridge with the same HTTP client it uses for a
// server, so these tests drive that client against a stand-in for the
// bridge's standalone routes, with the answers the bridge gives
// (`crates/platform-device/tests/standalone.rs` checks the bridge itself).
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createObjectsApiClient} from './api';
import {ObjectHome} from './ObjectPages';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const WORKSPACE = '0190c0de-0000-7000-8000-000000000001';
const owner = {id: '0190c0de-0000-7000-8000-0000000000aa', name: 'Ada Lovelace'};

type Row = {id: string; name: string; version: number; starts: string};

/** A local workspace's bridge: one Visits object, the record query and record writes. */
function localBridge(rows: Row[], options: {refuse?: string} = {}) {
  const calls: {method: string; url: string; body?: Record<string, unknown>}[] = [];
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
  const record = (row: Row) => ({id: row.id, name: row.name, owner, created_at: '2026-12-01T09:00:00.000000Z', created_by: owner, updated_at: '2026-12-01T09:00:00.000000Z', updated_by: owner, version: row.version, is_deleted: false, archived_at: null, 'custom:starts_at': row.starts});
  const field = (api_name: string, label: string, field_type: string, indexed: boolean) => ({api_name, label, description: null, field_type, origin: 'workspace', required: false, unique: false, indexed, reference_object: null, delete_behaviour: null, version: 1, access: {read: true, edit: true}});
  const object = {api_name: 'custom:visit', label: 'Visit', plural_label: 'Visits', description: null, origin: 'workspace', key_prefix: 'a01', name_label: 'Name', in_navigation: true, version: 1, access: {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true},
    fields: [field('custom:starts_at', 'Starts at', 'date_time', true), field('custom:notes', 'Notes', 'text', false)]};
  const prefix = `/api/v1/workspaces/${WORKSPACE}`;
  const fetcher = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), 'https://device.invalid');
    const method = init?.method ?? 'GET';
    const body = typeof init?.body === 'string' ? JSON.parse(init.body) as Record<string, unknown> : undefined;
    calls.push({method, url: url.pathname + url.search, body});
    const path = url.pathname.slice(prefix.length);
    if (method === 'GET' && path === '/objects/custom%3Avisit') return json(200, object);
    if (method === 'GET' && path === '/query') {
      const q = url.searchParams.get('q') ?? '';
      const range = /custom:starts_at >= (\S+) AND custom:starts_at < (\S+)/.exec(q);
      if (!range) return json(400, {code: 'validation.failed', errors: [{field: 'q', code: 'query.syntax', detail: 'unexpected'}]});
      const [from, to] = [Date.parse(range[1] ?? ''), Date.parse(range[2] ?? '')];
      const data = rows.filter(row => Date.parse(row.starts) >= from && Date.parse(row.starts) < to).sort((a, b) => a.starts.localeCompare(b.starts))
        .map(row => ({id: row.id, name: row.name, version: row.version, calendar_value: row.starts}));
      return json(200, {object: 'custom:visit', columns: [{key: 'name', type: 'text'}, {key: 'version', type: 'number'}, {key: 'calendar_value', type: 'date_time'}], data, next_cursor: null});
    }
    const one = /^\/objects\/custom%3Avisit\/records\/([^/?]+)$/.exec(path);
    if (method === 'PATCH' && one) {
      const row = rows.find(item => item.id === one[1]);
      if (!row) return json(404, {code: 'records.not_found'});
      if (body?.expected_version !== row.version) return json(409, {code: 'records.version_conflict'});
      if (options.refuse) return json(400, {code: 'validation.failed', errors: [{field: 'custom:starts_at', code: 'records.validation_rule', detail: options.refuse}]});
      row.version += 1;
      // The engine stores microseconds, as the bridge answers.
      if (typeof body['custom:starts_at'] === 'string') row.starts = new Date(body['custom:starts_at']).toISOString().replace('Z', '000Z');
      return json(200, record(row));
    }
    if (method === 'POST' && path === '/objects/custom%3Avisit/records') {
      const row = {id: `a01${String(rows.length + 1).padStart(13, '0')}`, name: String(body?.name ?? ''), version: 1, starts: String(body?.['custom:starts_at'] ?? '')};
      rows.push(row);
      return json(201, record(row));
    }
    // Every route the bridge does not serve in a local workspace.
    return json(403, {code: 'local.unavailable'});
  });
  return {client: createObjectsApiClient(WORKSPACE, fetcher as unknown as typeof fetch), calls};
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  window.localStorage.clear();
  window.localStorage.setItem('limiara.objects.view.custom:visit', 'calendar');
  vi.useFakeTimers({toFake: ['Date'], now: new Date(2026, 11, 9, 12)});
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: false, media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as MediaQueryList);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const settle = () => act(async () => { for (let i = 0; i < 5; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const cell = (key: string) => container.querySelector(`[data-cell="${key}"]`) as HTMLElement;
const at = (day: number, hours: number, minutes = 0) => new Date(2026, 11, day, hours, minutes).toISOString().replace('Z', '000Z');

async function home(client: ReturnType<typeof localBridge>['client']) {
  await act(async () => { root.render(<ObjectHome client={client} apiName="custom:visit" onNavigate={vi.fn()} />); });
  await settle();
}

async function drag(name: string, target: string) {
  const entry = [...container.querySelectorAll('.record-calendar__entry')].find(item => item.textContent?.includes(name)) as HTMLElement;
  const data = {effectAllowed: '', dropEffect: '', setData: vi.fn(), getData: vi.fn()};
  for (const [element, type] of [[entry, 'dragstart'], [cell(target), 'dragover'], [cell(target), 'drop']] as const) {
    await act(async () => {
      const event = new Event(type, {bubbles: true, cancelable: true});
      Object.defineProperty(event, 'dataTransfer', {value: data});
      element.dispatchEvent(event);
    });
  }
  await settle();
}

describe('the calendar in a local workspace (#357)', () => {
  it('loads only the shown days through the bridge\'s record query', async () => {
    const bridge = localBridge([{id: 'a010000000000001', name: 'Boiler service', version: 1, starts: at(9, 9, 30)}, {id: 'a010000000000002', name: 'Next year', version: 1, starts: '2027-02-01T09:00:00.000000Z'}]);
    await home(bridge.client);
    const query = bridge.calls.find(call => call.url.startsWith(`/api/v1/workspaces/${WORKSPACE}/query?`));
    expect(query).toBeDefined();
    const q = new URL(query?.url ?? '', 'https://device.invalid').searchParams;
    expect(q.get('q')).toContain('AS calendar_value FROM custom:visit WHERE custom:starts_at >= ');
    expect(q.get('page_size')).toBe('200');
    expect(cell('2026-12-09').textContent).toContain('Boiler service');
    expect(container.textContent).not.toContain('Next year');
    expect(container.textContent).not.toContain('Not available in a local workspace');
  });

  it('moves an entry with an update the bridge saves, and creates one from a slot', async () => {
    const rows = [{id: 'a010000000000001', name: 'Boiler service', version: 1, starts: at(9, 9, 30)}];
    const bridge = localBridge(rows);
    await home(bridge.client);
    await drag('Boiler service', '2026-12-16');
    expect(bridge.calls.find(call => call.method === 'PATCH')).toMatchObject({url: `/api/v1/workspaces/${WORKSPACE}/objects/custom%3Avisit/records/a010000000000001`, body: {expected_version: 1, 'custom:starts_at': new Date(2026, 11, 16, 9, 30).toISOString()}});
    expect(rows[0]?.version).toBe(2);
    expect(cell('2026-12-16').textContent).toContain('Boiler service');

    // New from the 18th: the existing form, its date filled in, saved through the bridge.
    const add = cell('2026-12-18').querySelector('.record-calendar__new') as HTMLButtonElement;
    await act(async () => { add.click(); });
    await settle();
    const name = [...document.querySelectorAll<HTMLInputElement>('.ui-modal input')].find(input => input.labels?.[0]?.textContent?.startsWith('Name')) as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    await act(async () => { setter?.call(name, 'Heat pump install'); name.dispatchEvent(new Event('input', {bubbles: true})); });
    const save = [...document.querySelectorAll('.ui-modal button')].find(item => item.textContent?.trim() === 'Save') as HTMLButtonElement;
    await act(async () => { save.click(); });
    await settle();
    expect(bridge.calls.find(call => call.method === 'POST')?.body).toMatchObject({name: 'Heat pump install', 'custom:starts_at': new Date(2026, 11, 18, 9).toISOString()});
    expect(rows.map(row => row.name)).toEqual(['Boiler service', 'Heat pump install']);
  });

  it('puts an entry back when the bridge refuses the move', async () => {
    const rows = [{id: 'a010000000000001', name: 'Boiler service', version: 1, starts: at(9, 9, 30)}];
    const bridge = localBridge(rows, {refuse: 'Visits need a technician.'});
    await home(bridge.client);
    await drag('Boiler service', '2026-12-16');
    expect(cell('2026-12-09').textContent).toContain('Boiler service');
    expect(cell('2026-12-16').textContent).not.toContain('Boiler service');
    expect(container.textContent).toContain('Visits need a technician.');
    expect(rows[0]?.version).toBe(1);
  });
});
