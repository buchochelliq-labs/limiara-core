// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {renderToStaticMarkup} from 'react-dom/server';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createWorkspaceSettingsClient, timeZoneNames, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';
import {TimeZoneSettingsPage} from './TimeZoneSettingsPage';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspace = '018f0000-0000-7000-8000-000000000001';
/** The page's text without the isolation marks the formatter puts around values. */
const text = (node: Element) => (node.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

describe('the workspace settings client', () => {
  it('reads the settings and sends a change with the version read', async () => {
    const fetcher = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'Europe/London', version: 0}))
      .mockResolvedValueOnce(answer({time_zone: 'Europe/Lisbon', effective_time_zone: 'Europe/Lisbon', version: 1}));
    const client = createWorkspaceSettingsClient(workspace, fetcher);
    expect(await client.get()).toEqual({timeZone: null, effectiveTimeZone: 'Europe/London', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: 0});
    expect(await client.update('Europe/Lisbon', 0)).toEqual({timeZone: 'Europe/Lisbon', effectiveTimeZone: 'Europe/Lisbon', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: 1});
    const [url, init] = fetcher.mock.calls[1] ?? [];
    expect(url).toBe(`/api/v1/workspaces/${workspace}/objects/workspace-settings`);
    expect(init?.method).toBe('PUT');
    expect(JSON.parse(String(init?.body))).toEqual({time_zone: 'Europe/Lisbon', expected_version: 0});
  });

  it('names what went wrong', async () => {
    for (const [status, problem] of [[400, 'invalid'], [409, 'conflict'], [403, 'denied'], [500, 'unavailable']] as const) {
      const client = createWorkspaceSettingsClient(workspace, vi.fn<typeof fetch>().mockResolvedValue(answer({}, status)));
      await expect(client.update(null, 0)).rejects.toMatchObject({problem});
    }
    const odd = createWorkspaceSettingsClient(workspace, vi.fn<typeof fetch>().mockResolvedValue(answer({time_zone: 7})));
    await expect(odd.get()).rejects.toBeInstanceOf(WorkspaceSettingsError);
  });

  it('lists time zones with the chosen one among them', () => {
    const names = timeZoneNames('Mars/Olympus');
    expect(names).toContain('Mars/Olympus');
    expect(names).toContain('UTC');
    expect([...names].sort((a, b) => a.localeCompare(b, 'en'))).toEqual(names);
  });
});

// The time zone page never changes the default theme.
const setDefaultTheme = async (): Promise<WorkspaceSettings> => { throw new Error('not the time zone page’s to change'); };
const setAddressLookup = setDefaultTheme;
const setContactsExportIos = setDefaultTheme;

describe('Settings → Time zone', () => {
  let container: HTMLDivElement;
  let root: Root;
  beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); });
  afterEach(() => { act(() => root.unmount()); container.remove(); });

  it('is shown only to holders of objects.manage', () => {
    const client: WorkspaceSettingsClient = {get: async () => { throw new Error('x'); }, update: async () => { throw new Error('x'); }, setDefaultTheme, setAddressLookup, setContactsExportIos};
    expect(renderToStaticMarkup(<TimeZoneSettingsPage workspaceId={workspace} canManage={false} />)).toContain('Permission needed');
    expect(renderToStaticMarkup(<TimeZoneSettingsPage workspaceId={workspace} canManage client={client} />)).toContain('Loading the time zone setting');
  });

  it('starts at the system default, saves a choice and goes back', async () => {
    let settings: WorkspaceSettings = {timeZone: null, effectiveTimeZone: 'Europe/London', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: 0};
    const update = vi.fn(async (zone: string | null, version: number) => {
      settings = {timeZone: zone, effectiveTimeZone: zone ?? 'Europe/London', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: version + 1};
      return settings;
    });
    await act(async () => { root.render(<TimeZoneSettingsPage workspaceId={workspace} canManage client={{get: async () => settings, update, setDefaultTheme, setAddressLookup, setContactsExportIos}} />); });
    const select = container.querySelector('select') as HTMLSelectElement;
    expect(select.value).toBe('');
    expect(select.options[0]?.textContent).toBe('System default');
    expect(text(container)).toContain('In use now: Europe/London');

    await act(async () => { select.value = 'Europe/Lisbon'; select.dispatchEvent(new Event('change', {bubbles: true})); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(update).toHaveBeenLastCalledWith('Europe/Lisbon', 0);
    expect(text(container)).toContain('The workspace now uses Europe/Lisbon.');

    await act(async () => { select.value = ''; select.dispatchEvent(new Event('change', {bubbles: true})); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(update).toHaveBeenLastCalledWith(null, 1);
    expect(text(container)).toContain('The workspace now uses the system default, Europe/London.');
  });

  it('says when someone else changed it first', async () => {
    const settings: WorkspaceSettings = {timeZone: null, effectiveTimeZone: 'UTC', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: 0};
    const update = async () => { throw new WorkspaceSettingsError('conflict'); };
    await act(async () => { root.render(<TimeZoneSettingsPage workspaceId={workspace} canManage client={{get: async () => settings, update, setDefaultTheme, setAddressLookup, setContactsExportIos}} />); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(text(container)).toContain('Someone changed this setting since you opened it.');
  });
});
