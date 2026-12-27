// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AddressLookupContext} from './AddressFinder';
import {AddressLookupSettingsPage} from './AddressLookupSettingsPage';
import {addressLookupCountries, notAvailable, readAddressLookupState, type AddressLookupState} from './addressLookup';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type AddressLookupChange, type AddressLookupSetting, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspaceId = '018f0000-0000-7000-8000-000000000001';
/** The page's text without the isolation marks the formatter puts around values. */
const text = (node: Element) => (node.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
const offState: AddressLookupState = {available: true, on: false, provider: 'Apple Maps', listsNumbers: false, needsConnection: true, countryUsed: false, pauseMs: 300, minChars: 3};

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
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {ios: true, saved_ios: true, windows: true, web: 'yes'}, version: 1}));
    const client = createWorkspaceSettingsClient(workspaceId, fetcher);
    expect((await client.get()).addressLookup).toEqual({});
    // Only known platforms with a decision are read.
    expect((await client.setAddressLookup({ios: true}, 0)).addressLookup).toEqual({ios: true, saved_ios: true});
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

const save = () => act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });

describe('Settings → Address lookup', () => {
  it('offers the iPhone’s own maps, on by default, or off, and says what is sent and to whom', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const select = container.querySelector('select') as HTMLSelectElement;
    expect(container.querySelector('input[type="radio"]')).toBeNull();
    expect(text(container.querySelector(`label[for="${CSS.escape(select.id)}"]`) as Element)).toBe('Suggestions on iPhone');
    const described = container.querySelector(`#${CSS.escape(select.getAttribute('aria-describedby') ?? '')}`);
    expect(text(described as Element)).toBe('What is typed in the address box goes to Apple, and so does the suggestion a member taps. With a house number go the street and town picked before it. Names, phone numbers, notes and other fields are never sent. With what is typed goes a country, so that addresses there come first: the one of the workspace’s time zone or, while no time zone is chosen, the one picked as Region in the settings of that iPhone. It never comes from where the iPhone is, its own time zone, its network or its SIM. Some countries have a list of towns, areas and streets inside the app. There, what is typed is looked up in the list first, and nothing picked from it is sent by itself: only what the list has no town for goes to Apple, and what a member taps “Search the maps” for, with the town picked. With a house number also goes the first part of the postcode, where the town has two streets of that name.');
    expect([...select.options].map(option => text(option))).toEqual(['Apple Maps (default)', 'Off']);
    // Nothing chosen yet is the default: on.
    expect(select.value).toBe('platform');

    await choose(select, 'off');
    await save();
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: false}, 3);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Address lookup is saved.');

    // Back to Apple Maps is back to the default.
    await choose(select, 'platform');
    await save();
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: null}, 4);
    expect(state.settings.addressLookup).toEqual({});
  });

  it.each([{}, {ios: true}])('asks about saved addresses apart, off until turned on, with %j stored', async stored => {
    const {state, client} = workspace(stored);
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const [, positions] = [...container.querySelectorAll('select')];
    expect(text(container.querySelector(`label[for="${CSS.escape(positions!.id)}"]`) as Element)).toBe('Map positions on iPhone');
    // A yes to what is typed is none to what is saved.
    expect(positions!.value).toBe('off');
    const said = text(container.querySelector(`#${CSS.escape(positions!.getAttribute('aria-describedby') ?? '')}`) as Element);
    expect(said).toContain('sends the saved addresses on a member’s schedule, today’s and later ones, to Apple');
    expect(said).toContain('even when the map is not opened, to ask when they arrive');
    await save();
    expect(client.setAddressLookup).not.toHaveBeenCalled();
    await choose(positions!, 'on');
    await save();
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({saved_ios: true}, 3);
    await choose(positions!, 'off');
    await save();
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({saved_ios: false}, 4);
    expect(state.settings.addressLookup).toEqual({...stored, saved_ios: false});
  });

  it('offers the iPhone only, the one platform with an engine', async () => {
    const {client} = workspace();
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    expect([...container.querySelectorAll('label')].map(text).filter(label => label.startsWith('Suggestions on'))).toEqual(['Suggestions on iPhone']);
  });

  it.each([true, false])('says nothing of a country where the engine takes none (managing: %s)', async canManage => {
    const {client} = workspace();
    const taken = addressLookupCountries.ios;
    addressLookupCountries.ios = 'none';
    try {
      await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={canManage} client={client} />); });
      expect(text(container)).toContain('goes to Apple');
      expect(text(container)).not.toMatch(/country|Region|time zone/);
      act(() => root.unmount());
      root = createRoot(container);
      addressLookupCountries.ios = 'any';
      await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={canManage} client={client} />); });
      expect(text(container)).toContain('With what is typed goes a country');
      expect(text(container)).not.toContain('only when it is one of these');
    } finally { if (taken) addressLookupCountries.ios = taken; }
  });

  it.each([[true, 'a country is sent now'], [false, 'no country is sent now']] as const)('says which countries can be sent, and whether this device sends one: %s', async (countryUsed, said) => {
    const {client} = workspace();
    const device = {state: async () => ({...offState, on: true, countryUsed}), suggest: async () => [], place: async () => null, list: async () => ({rows: [], total: 0})};
    const page = (given: typeof device | null) => <AddressLookupContext.Provider value={given && {client: given}}><AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} /></AddressLookupContext.Provider>;
    await act(async () => { root.render(page(device)); });
    expect(text(container)).toContain('one of these: Australia, Canada, Germany, Spain, France, United Kingdom, Ireland, Italy, Netherlands, New Zealand, Portugal, and United States.');
    expect(text(container)).toContain(`On this device, ${said}.`);
    // Not where lookup is off, nor in a browser, which has no shell to ask.
    await act(async () => { root.render(page({...device, state: async () => offState})); });
    expect(text(container)).not.toContain('On this device');
    await act(async () => { root.render(page(null)); });
    expect(text(container)).not.toContain('On this device');
  });

  it.each([true, false])('says that the phone’s Region is used until a time zone is chosen (managing: %s)', async canManage => {
    const {state, client} = workspace();
    const said = 'No time zone is chosen for this workspace, so each iPhone uses the Region picked in its own settings. One with no Region sends no country.';
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={canManage} client={client} />); });
    expect(text(container)).toContain(said);
    act(() => root.unmount());
    root = createRoot(container);
    state.settings = {...state.settings, timeZone: 'Europe/Lisbon'};
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={canManage} client={client} />); });
    expect(text(container)).not.toContain(said);
  });

  it.each([true, false])('shows whose places are in the app, with what their licence asks for, even with the maps off (managing: %s)', async canManage => {
    const {client} = workspace({ios: false});
    const lists = {steps: ['town' as const, 'street' as const], credit: 'Example Survey', statements: ['Contains example data 2026.', 'Contains post data.'], licence: 'Example Licence', minChars: 2};
    const device = {state: async () => ({...offState, lists}), suggest: async () => [], place: async () => null, list: async () => ({rows: [], total: 0})};
    const page = (given: typeof device | null) => <AddressLookupContext.Provider value={given && {client: given}}><AddressLookupSettingsPage workspaceId={workspaceId} canManage={canManage} client={client} /></AddressLookupContext.Provider>;
    await act(async () => { root.render(page(device)); });
    expect(text(container)).toContain('come from a list by Example Survey, under the Example Licence.');
    for (const statement of lists.statements) expect(text(container)).toContain(statement);
    await act(async () => { root.render(page(null)); });
    expect(text(container)).not.toContain('Places in the app');
    // What is sent, and what is not, is said on any device.
    expect(text(container)).toContain('nothing picked from it is sent by itself');
  });

  it('has no map positions while lookup is off', async () => {
    const {client} = workspace({ios: false, saved_ios: true});
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const [suggestions, positions] = [...container.querySelectorAll('select')];
    expect([positions!.disabled, positions!.value]).toEqual([true, 'off']);
    // What was decided about them is as it was once lookup is back.
    await choose(suggestions!, 'platform');
    expect([positions!.disabled, positions!.value]).toEqual([false, 'on']);
    await save();
    expect(client.setAddressLookup).toHaveBeenLastCalledWith({ios: null}, 3);
  });

  it('reads a workspace that turned it on as Apple Maps, and saves nothing unchanged', async () => {
    const {client} = workspace({ios: true});
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    expect((container.querySelector('select') as HTMLSelectElement).value).toBe('platform');
    await save();
    expect(client.setAddressLookup).not.toHaveBeenCalled();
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
    expect(text(container.querySelector('dl') as Element)).toBe('Suggestions on iPhoneApple MapsMap positions on iPhoneOff');
    expect(text(container)).toContain('Only members who can manage map settings can change this.');
    const offClient = workspace({ios: false}).client;
    await act(async () => { root.render(<AddressLookupSettingsPage workspaceId={workspaceId} canManage={false} client={offClient} />); });
    expect(text(container.querySelector('dl') as Element)).toBe('Suggestions on iPhoneOffMap positions on iPhoneOff');
  });
});
