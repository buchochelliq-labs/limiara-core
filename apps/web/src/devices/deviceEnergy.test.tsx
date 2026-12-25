// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {renderToStaticMarkup} from 'react-dom/server';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AppShell} from '../shell/AppShell';
import {shellFixture} from '../shell/data';
import {DeviceEnergyPage, DeviceEnergyView, deviceEnergyRoute, type DeviceEnergyLoad} from './DeviceEnergyPage';
import {createSharedEnergyApiClient, SharedEnergyApiError, sharedEnergyPageFromApi, type SharedDay, type SharedEnergyClient, type SharedEnergyPage} from './energy';

/** Text without the marks that isolate a value inside a message. */
const plain = (text: string) => text.replace(/[\u2068\u2069]/g, '');

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspace = '018f0000-0000-7000-8000-000000000001';
const noop = () => undefined;

function respond(status: number, body: unknown = {}) {
  return vi.fn(async () => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}})) as unknown as typeof fetch;
}

const totals = {cpu_seconds: 40, gpu_seconds: 0, foreground_seconds: 600, background_seconds: 0, written_bytes: 0, wifi_up_bytes: 0, wifi_down_bytes: 0, cellular_up_bytes: 0, cellular_down_bytes: 0};

/** As the server answers a caller who may also manage devices. */
const identified = {
  days: 30, retention_days: 90, next: '2026-12-05.018f0000-0000-7000-8000-0000000000d1',
  data: [
    {device: {id: 'd1', platform: 'ios', name: "Ada's <b>phone</b>", member: {id: 'u1', name: 'Ada <i>Lovelace</i>'}},
      day: '2026-12-06', received_at: '2026-12-07T08:00:00Z', app_version: '0.4.0', os_version: 'iPhone OS 18.2 (22C152)', model: 'iPhone16,1',
      totals, actions: [{name: 'sync_push', count: 12, cpu_seconds: 3.2, written_bytes: 0, average_memory_bytes: 0, average_seconds: 0.2}, {name: 'search', count: 4, cpu_seconds: 0.4, written_bytes: 0, average_memory_bytes: 0, average_seconds: 0.05}]},
    {device: {id: 'd2', platform: 'ios', name: 'Field phone', member: {id: 'u2', name: null}},
      day: '2026-12-06', received_at: '2026-12-07T08:00:00Z', app_version: '0.4.0', os_version: '17.6', model: 'iPhone14,5',
      totals: {...totals, cpu_seconds: 80}, actions: [{name: 'sync_push', count: 30, cpu_seconds: 9.1, written_bytes: 0, average_memory_bytes: 0, average_seconds: 0.4}]},
  ],
};

/** As the server answers a caller who may not manage devices: no names. */
const anonymous = {
  ...identified, next: null,
  data: identified.data.map(row => ({...row, device: {id: row.device.id, platform: row.device.platform}})),
};

function ready(body: unknown, extra: Partial<Extract<DeviceEnergyLoad, {status: 'ready'}>> = {}): DeviceEnergyLoad {
  const page = sharedEnergyPageFromApi(body);
  return {status: 'ready', rows: page.data, next: page.next, loadingMore: false, moreFailed: false, ...extra};
}

function view(load: DeviceEnergyLoad, which: 'action' | 'day' = 'action') {
  return renderToStaticMarkup(<DeviceEnergyView load={load} period={30} view={which} onNavigate={noop} onPeriod={noop} onView={noop} onRetry={noop} onMore={noop} />);
}

describe('the battery use devices shared', () => {
  it('reads a page from the kernel route, with its cursor', async () => {
    const fetcher = respond(200, identified);
    const client = createSharedEnergyApiClient(workspace, fetcher);
    const page = await client.page({days: 30, after: '2026-12-06.d0'});
    expect(page.data).toHaveLength(2);
    expect(page.next).toBe(identified.next);
    expect(page.data[0]?.device.member).toEqual({id: 'u1', name: 'Ada <i>Lovelace</i>'});
    expect(page.data[0]?.totals.cpuSeconds).toBe(40);
    expect(vi.mocked(fetcher).mock.calls[0]?.[0]).toBe(`/api/v1/workspaces/${workspace}/devices/energy?days=30&after=2026-12-06.d0`);
    await expect(createSharedEnergyApiClient(workspace, respond(403)).page({days: 30})).rejects.toMatchObject({reason: 'denied'});
    await expect(createSharedEnergyApiClient(workspace, respond(503)).page({days: 30})).rejects.toMatchObject({reason: 'unavailable'});
    const offline = vi.fn(async () => { throw new TypeError('offline'); }) as unknown as typeof fetch;
    await expect(createSharedEnergyApiClient(workspace, offline).page({days: 30})).rejects.toBeInstanceOf(SharedEnergyApiError);
  });

  it('drops rows it cannot place and numbers it cannot trust', () => {
    const page = sharedEnergyPageFromApi({data: [
      {device: {id: 'd1'}, day: 'yesterday'},
      {day: '2026-12-06'},
      {device: {id: 'd1', platform: 'ios'}, day: '2026-12-06', totals: {cpu_seconds: -3, written_bytes: 'lots'}, actions: [{name: 'search', count: Infinity}, {count: 2}]},
    ]});
    expect(page.data).toHaveLength(1);
    expect(page.data[0]?.totals.cpuSeconds).toBe(0);
    expect(page.data[0]?.actions).toEqual([{name: 'search', count: 0, cpuSeconds: 0, writtenBytes: 0, averageSeconds: 0}]);
    expect(page.next).toBeNull();
  });

  it('compares devices per action, with names only when the answer carries them, as text', () => {
    const html = plain(view(ready(identified)));
    expect(html).toContain('<h1 tabindex="-1">Battery use by device</h1>');
    expect(html).toContain('Ada&#x27;s &lt;b&gt;phone&lt;/b&gt;');
    expect(html).toContain('Ada &lt;i&gt;Lovelace&lt;/i&gt;');
    expect(html).not.toContain('<b>phone</b>');
    expect(html).toContain('Former member');
    expect(html).toContain('iPhone16,1');
    const rows = [...html.matchAll(/<th scope="row">([^<]+)<\/th>/g)].map(match => match[1]);
    expect(rows).toEqual(['Sync push', 'Search']);
    expect(html).toContain('12 runs, 3.2 s processor time');
    expect(html).toContain('30 runs, 9.1 s processor time');
    // A device that did not run an action that day.
    expect(html).toContain('<td>—</td>');
    expect(html).toContain('Load more days');

    const unnamed = view(ready(anonymous));
    expect(unnamed).toContain('Device 1');
    expect(unnamed).toContain('Device 2');
    expect(unnamed).not.toContain('Ada');
    expect(unnamed).not.toContain('Field phone');
    expect(unnamed).not.toContain('Load more days');
  });

  it('compares devices per day', () => {
    const html = plain(view(ready(identified), 'day'));
    expect(html).toContain('Each device’s processor time and time on screen, by day');
    expect(html).toContain('40 s processor time');
    expect(html).toContain('1.3 min processor time');
    expect(html).toContain('16 marked actions');
  });

  it('renders loading, empty, denied, unavailable and load-more states', () => {
    expect(view({status: 'loading'})).toContain('Loading the battery use devices shared');
    expect(view(ready({data: []}))).toContain('No device has shared its battery use');
    const denied = view({status: 'denied'});
    expect(denied).toContain('You cannot see the battery use devices shared');
    expect(denied).not.toContain('device-energy-period');
    const unavailable = view({status: 'unavailable'});
    expect(unavailable).toContain('could not be loaded');
    expect(unavailable).toContain('Try again');
    expect(view(ready(identified, {moreFailed: true}))).toContain('More days could not be loaded');
    expect(view(ready(identified, {loadingMore: true}))).toContain('aria-busy="true"');
    const controls = view(ready(identified));
    expect(controls).toContain('<label for="device-energy-period">Period</label>');
    expect(controls).toContain('<label for="device-energy-view">Compare</label>');
  });
});

describe('the page', () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  async function render(element: React.ReactElement) {
    await act(async () => { root.render(element); });
    await act(async () => { await Promise.resolve(); });
  }

  function button(name: string): HTMLButtonElement {
    const found = [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name);
    if (!found) throw new Error(`no button ${name}: ${container.innerHTML}`);
    return found;
  }

  it('loads more days through the cursor and adds them', async () => {
    const first = sharedEnergyPageFromApi(identified);
    const second: SharedEnergyPage = {...first, next: null, data: [{...(first.data[0] as SharedDay), day: '2026-12-05'}]};
    const page = vi.fn(async (query: {days: number; after?: string}) => (query.after ? second : first));
    await render(<DeviceEnergyPage client={{page}} canRead onNavigate={noop} />);
    expect(container.textContent).toContain('2 daily summaries from 2 devices so far');
    await act(async () => button('Load more days').click());
    await act(async () => { await Promise.resolve(); });
    expect(page).toHaveBeenLastCalledWith({days: 30, after: identified.next}, expect.any(AbortSignal));
    expect(container.textContent).toContain('3 daily summaries from 2 devices.');
    expect(container.textContent).not.toContain('Load more days');
  });

  it('drops more days asked for under a period the member has since changed', async () => {
    const first = sharedEnergyPageFromApi(identified);
    const week: SharedEnergyPage = {...first, next: null, data: [{...(first.data[1] as SharedDay), day: '2026-12-04'}]};
    const older: SharedEnergyPage = {...first, next: 'stale-cursor', data: [{...(first.data[0] as SharedDay), day: '2026-11-20'}]};
    let finish: (value: SharedEnergyPage) => void = noop;
    const page = vi.fn((query: {days: number; after?: string}) => {
      if (query.after) return new Promise<SharedEnergyPage>(resolve => { finish = resolve; });
      return Promise.resolve(query.days === 7 ? week : first);
    });
    await render(<DeviceEnergyPage client={{page}} canRead onNavigate={noop} />);
    // More days are asked for under 30 days...
    await act(async () => button('Load more days').click());
    // ...then the member picks 7 days, whose page comes first.
    const select = container.querySelector<HTMLSelectElement>('#device-energy-period');
    if (!select) throw new Error('no period');
    await act(async () => {
      select.value = '7';
      select.dispatchEvent(new Event('change', {bubbles: true}));
    });
    await act(async () => { await Promise.resolve(); });
    const shown = container.textContent;
    expect(shown).not.toContain('Load more days');
    // The older answer arrives last, and changes nothing.
    await act(async () => finish(older));
    await act(async () => { await Promise.resolve(); });
    expect(container.textContent).toBe(shown);
  });

  it('asks nothing of the server without the permission', async () => {
    const page = vi.fn(async () => sharedEnergyPageFromApi(identified));
    await render(<DeviceEnergyPage client={{page}} canRead={false} onNavigate={noop} />);
    expect(container.textContent).toContain('You cannot see the battery use devices shared');
    expect(page).not.toHaveBeenCalled();
  });

  it('shows the denied state when the server refuses', async () => {
    const client: SharedEnergyClient = {page: vi.fn(async () => { throw new SharedEnergyApiError('denied'); })};
    await render(<DeviceEnergyPage client={client} canRead onNavigate={noop} />);
    expect(container.textContent).toContain('You cannot see the battery use devices shared');
  });

  it('reads again for another period', async () => {
    const page = vi.fn(async () => sharedEnergyPageFromApi(anonymous));
    await render(<DeviceEnergyPage client={{page}} canRead onNavigate={noop} />);
    const select = container.querySelector<HTMLSelectElement>('#device-energy-period');
    if (!select) throw new Error('no period');
    await act(async () => {
      select.value = '7';
      select.dispatchEvent(new Event('change', {bubbles: true}));
    });
    await act(async () => { await Promise.resolve(); });
    expect(page).toHaveBeenLastCalledWith({days: 7}, expect.anything());
  });
});

describe('settings navigation', () => {
  it('lists the page under Settings for administrators who may read it, as Devices is', () => {
    const allowed = {...shellFixture('ready'), permissions: ['devices.energy.read']};
    const settings = renderToStaticMarkup(<AppShell model={allowed} route="/settings" onNavigate={noop} onWorkspaceChange={noop} onRetry={noop} />);
    expect(settings).toContain(`href="${deviceEnergyRoute}"`);
    expect(settings).toContain('Battery use by device');
    const member = {...shellFixture('ready'), permissions: ['contacts.people.read']};
    const hidden = renderToStaticMarkup(<AppShell model={member} route="/settings" onNavigate={noop} onWorkspaceChange={noop} onRetry={noop} />);
    expect(hidden).not.toContain(deviceEnergyRoute);
    const denied = renderToStaticMarkup(<AppShell model={member} route={deviceEnergyRoute} onNavigate={noop} onWorkspaceChange={noop} onRetry={noop} />);
    expect(denied).toContain('You cannot see the battery use devices shared');
  });
});
