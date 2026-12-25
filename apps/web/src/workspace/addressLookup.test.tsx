// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AddressLookupSettingsPage} from './AddressLookupSettingsPage';
import {notAvailable, readAddressLookupState, type AddressLookupState} from './addressLookup';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type AddressLookupChange, type AddressLookupSetting, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspaceId = '018f0000-0000-7000-8000-000000000001';
/** The page's text without the isolation marks the formatter puts around values. */
const text = (node: Element) => (node.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
const offState: AddressLookupState = {available: true, on: false, provider: 'Apple Maps', pauseMs: 300, minChars: 3};

/** A workspace's settings, which can be made to conflict or refuse a change. */
function workspace(addressLookup: AddressLookupSetting = {}) {
  const state = {
    settings: {timeZone: null, effectiveTimeZone: 'UTC', defaultTheme: null, addressLookup, contactsExportIos: false, version: 3} as WorkspaceSettings,
    // Changes another member makes just before this one's next save.
    before: null as ((settings: WorkspaceSettings) => WorkspaceSettings) | null,
    refuse: null as WorkspaceSettingsError | null,
  };
  const client: WorkspaceSettingsClient = {
    get: vi.fn(async () => state.settings),
    update: async () => { throw new Error('the time zone is not changed here'); },
    setDefaultTheme: async () => { throw new Error('the theme is not changed here'); },
    setContactsExportIos: async () => { throw new Error('Add to Contacts is not changed here'); },
    setAddressLookup: vi.fn(async (change: AddressLookupChange, version: number) => {
      if (state.before) { state.settings = state.before(state.settings); state.before = null; }
      if (state.refuse) throw state.refuse;
      if (version !== state.settings.version) throw new WorkspaceSettingsError('conflict');
      const next: AddressLookupSetting = {...state.settings.addressLookup};
      for (const [platform, decision] of Object.entries(change) as [keyof AddressLookupSetting, boolean | null][]) {
        if (decision === null) delete next[platform]; else next[platform] = decision;
      }
      state.settings = {...state.settings, addressLookup: next, version: version + 1};
      return state.settings;
    }),
  };
  return {state, client};
}

describe('address lookup clients', () => {
  it('reads and changes the setting with the version read', async () => {
    const fetcher = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {}, version: 0}))
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {ios: true, windows: true, web: 'yes'}, version: 1}));
    const client = createWorkspaceSettingsClient(workspaceId, fetcher);
    expect((await client.get()).addressLookup).toEqual({});
    // Only known platforms with a decision are read.
    expect((await client.setAddressLookup({ios: true}, 0)).addressLookup).toEqual({ios: true});
    const [url, init] = fetcher.mock.calls[1] ?? [];
    expect(url).toBe(`/api/v1/workspaces/${workspaceId}/objects/workspace-settings`);
    expect(init?.method).toBe('PUT');
    expect(JSON.parse(String(init?.body))).toEqual({address_lookup: {ios: true}, expected_version: 0});
  });

  it('reads the device’s state, and anything else as not available', async () => {
    const device = vi.fn<typeof fetch>().mockResolvedValue(answer({available: true, on: false, provider: 'Apple Maps', pauseMs: 300}));
    expect(await readAddressLookupState(device)).toEqual(offState);
    expect(device.mock.calls[0]?.[0]).toBe('/api/device/address-lookup');
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockResolvedValue(answer({available: false, on: false})))).toEqual(notAvailable);
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockResolvedValue(answer({}, 404)))).toEqual(notAvailable);
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockRejectedValue(new TypeError('offline')))).toEqual(notAvailable);
  });
});

let container: HTMLDivElement;
let root: Root;
beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });

const click = async (label: string) => {
  const button = [...container.querySelectorAll('button')].find(candidate => candidate.textContent === label);
  expect(button, label).toBeDefined();
  await act(async () => { button?.dispatchEvent(new MouseEvent('click', {bubbles: true})); });
};

const choose = async (select: HTMLSelectElement, value: string) => {
  await act(async () => { select.value = value; select.dispatchEvent(new Event('change', {bubbles: true})); });
};

describe('Settings → Address lookup', () => {
  it('offers the iPhone’s own maps, on by default, or off, and says what is sent and to whom', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const select = container.querySelector('select') as HTMLSelectElement;
    expect(container.querySelector('input[type="radio"]')).toBeNull();
    expect(text(container.querySelector(`label[for="${CSS.escape(select.id)}"]`) as Element)).toBe('Suggestions on iPhone');
    const described = container.querySelector(`#${CSS.escape(select.getAttribute('aria-describedby') ?? '')}`);
    expect(text(described as Element)).toBe('Only what is typed in the address box, and an address to place on the phone’s map, is sent to Apple. When a member asks for the route to an address, their phone also sends where it is; Limiara never receives or stores it. Names, phone numbers, notes and other fields are never sent.');
    expect([...select.options].map(option => text(option))).toEqual(['Apple Maps (default)', 'Off']);
    // Nothing chosen yet is the default: on.
    expect(select.value).toBe('platform');

    await choose(select, 'off');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: false}, 3);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Address lookup is saved.');

    // Back to Apple Maps is an explicit yes.
    await choose(select, 'platform');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: true}, 4);
    expect(state.settings.addressLookup).toEqual({ios: true});
  });

  it('reads a workspace that turned it on as Apple Maps, and saves nothing unchanged', async () => {
    const {client} = workspace({ios: true});
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    expect((container.querySelector('select') as HTMLSelectElement).value).toBe('platform');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).not.toHaveBeenCalled();
  });

  it('says that a workspace has not chosen yet, and saving the default is choosing it', async () => {
    const {client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    expect(text(container)).toContain('Not chosen yet');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: true}, 3);
    expect(text(container)).not.toContain('Not chosen yet');
  });

  it('reads the settings again after a conflict', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    state.settings = {...state.settings, addressLookup: {ios: false}, version: 7};
    const select = container.querySelector('select') as HTMLSelectElement;
    await choose(select, 'off');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Someone changed the workspace’s settings');
    // The page now shows what is there: off.
    expect(select.value).toBe('off');
  });

  it('shows others where suggestions come from, without changing it', async () => {
    const {client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={false} client={client} />); });
    expect(container.querySelector('input')).toBeNull();
    expect(container.querySelector('button')).toBeNull();
    expect(text(container.querySelector('dl') as Element)).toBe('iPhoneApple Maps');
    expect(text(container)).toContain('Only members who can manage map settings can change this.');
    const offClient = workspace({ios: false}).client;
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={false} client={offClient} />); });
    expect(text(container.querySelector('dl') as Element)).toBe('iPhoneOff');
  });
});
