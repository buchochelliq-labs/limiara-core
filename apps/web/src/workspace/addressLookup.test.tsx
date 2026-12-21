// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AddressLookupAsk} from './AddressLookupAsk';
import {AddressLookupSettingsPage} from './AddressLookupSettingsPage';
import {decideAddressLookup, notAvailable, readAddressLookupState, type AddressLookupState} from './addressLookup';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type AddressLookupChange, type AddressLookupSetting, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspaceId = '018f0000-0000-7000-8000-000000000001';
/** The page's text without the isolation marks the formatter puts around values. */
const text = (node: Element) => (node.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
const undecided: AddressLookupState = {available: true, on: false, decided: false, provider: 'Apple Maps', pauseMs: 300, minChars: 3};

/** A workspace's settings, which can be made to conflict or refuse a change. */
function workspace(addressLookup: AddressLookupSetting = {}) {
  const state = {
    settings: {timeZone: null, effectiveTimeZone: 'UTC', defaultTheme: null, addressLookup, version: 3} as WorkspaceSettings,
    // Changes another member makes just before this one's next save.
    before: null as ((settings: WorkspaceSettings) => WorkspaceSettings) | null,
    refuse: null as WorkspaceSettingsError | null,
  };
  const client: WorkspaceSettingsClient = {
    get: vi.fn(async () => state.settings),
    update: async () => { throw new Error('the time zone is not changed here'); },
    setDefaultTheme: async () => { throw new Error('the theme is not changed here'); },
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
    const device = vi.fn<typeof fetch>().mockResolvedValue(answer({available: true, on: false, decided: false, provider: 'Apple Maps', pauseMs: 300}));
    expect(await readAddressLookupState(device)).toEqual(undecided);
    expect(device.mock.calls[0]?.[0]).toBe('/api/device/address-lookup');
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockResolvedValue(answer({available: false, on: false})))).toEqual(notAvailable);
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockResolvedValue(answer({}, 404)))).toEqual(notAvailable);
    expect(await readAddressLookupState(vi.fn<typeof fetch>().mockRejectedValue(new TypeError('offline')))).toEqual(notAvailable);
    // A shell that does not say whether it decided asks nothing.
    expect((await readAddressLookupState(vi.fn<typeof fetch>().mockResolvedValue(answer({available: true, on: false})))).decided).toBe(true);
  });

  it('retries a conflicting decision once, and keeps someone else’s', async () => {
    const {state, client} = workspace();
    state.before = settings => ({...settings, timeZone: 'Europe/Lisbon', version: settings.version + 1});
    expect((await decideAddressLookup(client, 'ios', true)).addressLookup).toEqual({ios: true});
    expect(client.setAddressLookup).toHaveBeenCalledTimes(2);

    const other = workspace();
    other.state.before = settings => ({...settings, addressLookup: {ios: false}, version: settings.version + 1});
    expect((await decideAddressLookup(other.client, 'ios', true)).addressLookup).toEqual({ios: false});
    expect(other.client.setAddressLookup).toHaveBeenCalledTimes(1);

    // Decided after the question appeared, before it was answered: the read already holds it.
    const decidedMeanwhile = workspace({ios: false});
    expect((await decideAddressLookup(decidedMeanwhile.client, 'ios', true)).addressLookup).toEqual({ios: false});
    expect(decidedMeanwhile.client.setAddressLookup).not.toHaveBeenCalled();

    const refused = workspace();
    refused.state.refuse = new WorkspaceSettingsError('denied');
    await expect(decideAddressLookup(refused.client, 'ios', true)).rejects.toMatchObject({problem: 'denied'});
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

describe('the first-time question', () => {
  it('asks a member who can decide, and saves Turn on as the workspace’s setting', async () => {
    const {state, client} = workspace();
    const onDecided = vi.fn();
    await act(async () => { root.render(<AddressLookupAsk workspaceId={workspaceId} lookup={undecided} canDecide client={client} onDecided={onDecided} />); });
    const section = container.querySelector('section');
    expect(section?.getAttribute('aria-labelledby')).toBe(container.querySelector('h3')?.id);
    expect(text(container)).toContain('Suggest addresses from Apple Maps?');
    expect(text(container)).toContain('Only what you type in the address box is sent to Apple. You can change this in Settings.');
    await click('Turn on');
    expect(client.setAddressLookup).toHaveBeenCalledWith({ios: true}, 3);
    expect(state.settings.addressLookup).toEqual({ios: true});
    expect(onDecided).toHaveBeenCalledWith(state.settings);
    expect(text(container.querySelector('[role="status"]') as Element)).toContain('Address suggestions from Apple Maps are on.');
  });

  it('saves Not now as off', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupAsk workspaceId={workspaceId} lookup={undecided} canDecide client={client} />); });
    await click('Not now');
    expect(state.settings.addressLookup).toEqual({ios: false});
    expect(text(container)).toContain('Address suggestions stay off.');
  });

  it('says when the answer could not be saved, and lets the member try again', async () => {
    const {state, client} = workspace();
    state.refuse = new WorkspaceSettingsError('unavailable');
    await act(async () => { root.render(<AddressLookupAsk workspaceId={workspaceId} lookup={undecided} canDecide client={client} />); });
    await click('Turn on');
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Your answer could not be saved.');
    state.refuse = null;
    await click('Turn on');
    expect(state.settings.addressLookup).toEqual({ios: true});
  });

  it('asks no one else: one line says an administrator can turn it on', async () => {
    const {client} = workspace();
    await act(async () => { root.render(<AddressLookupAsk workspaceId={workspaceId} lookup={undecided} canDecide={false} client={client} />); });
    expect(container.querySelector('button')).toBeNull();
    expect(text(container)).toBe('An administrator can turn on address suggestions in Settings.');
    expect(client.get).not.toHaveBeenCalled();
  });

  it('shows nothing once decided, or where the device has no maps', async () => {
    const {client} = workspace();
    for (const lookup of [{...undecided, decided: true}, {...undecided, decided: true, on: true}, notAvailable]) {
      await act(async () => { root.render(<AddressLookupAsk workspaceId={workspaceId} lookup={lookup} canDecide client={client} />); });
      expect(container.innerHTML).toBe('');
    }
  });
});

describe('Settings → Address lookup', () => {
  it('lets a holder decide for the iPhone, and says what is sent and to whom', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const fieldset = container.querySelector('fieldset');
    expect(text(fieldset?.querySelector('legend') as Element)).toBe('iPhone · Apple Maps');
    const described = container.querySelector(`#${CSS.escape(fieldset?.getAttribute('aria-describedby') ?? '')}`);
    expect(text(described as Element)).toBe('Only what is typed in the address box is sent to Apple. Names, phone numbers, notes and other fields are never sent.');
    const radios = [...container.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    expect(radios.map(radio => container.querySelector(`label[for="${CSS.escape(radio.id)}"]`)?.textContent)).toEqual(['Ask the first time', 'On', 'Off']);
    expect(radios.map(radio => radio.checked)).toEqual([true, false, false]);

    await act(async () => { radios[1]?.click(); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: true}, 3);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Address lookup is saved.');

    // Back to asking the first time.
    await act(async () => { radios[0]?.click(); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: null}, 4);
    expect(state.settings.addressLookup).toEqual({});
  });

  it('reads the settings again after a conflict', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    state.settings = {...state.settings, addressLookup: {ios: false}, version: 7};
    const radios = [...container.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    await act(async () => { radios[1]?.click(); });
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Someone changed the workspace’s settings');
    // The page now shows what is there: off.
    expect(radios.map(radio => radio.checked)).toEqual([false, false, true]);
  });

  it('shows others what was decided, without changing it', async () => {
    const {client} = workspace({ios: true});
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={false} client={client} />); });
    expect(container.querySelector('input')).toBeNull();
    expect(container.querySelector('button')).toBeNull();
    expect(text(container.querySelector('dl') as Element)).toBe('iPhone · Apple MapsOn');
    expect(text(container)).toContain('Only members who can manage map settings can change this.');
    const undecidedClient = workspace().client;
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={false} client={undecidedClient} />); });
    expect(text(container.querySelector('dl') as Element)).toContain('Not decided yet, so off');
  });
});
