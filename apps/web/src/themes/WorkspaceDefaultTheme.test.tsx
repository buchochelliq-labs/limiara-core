// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from '../workspace/settings';
import {themesFromApi} from './contributions';
import {ORIGINAL} from './original';
import {WorkspaceDefaultTheme} from './WorkspaceDefaultTheme';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const offered = (name: string, label: string) => ({...ORIGINAL, id: `platform.themes:${name}`, plugin: 'platform.themes', name, label});
const themes = themesFromApi({default: 'original', offered: [offered('tuga', 'Tuga'), offered('mae', 'Mãe')]});

/** A workspace's settings, which can be made to refuse a change. */
function workspace(defaultTheme: string | null = null) {
  const state = {settings: {timeZone: 'Europe/Lisbon', effectiveTimeZone: 'Europe/Lisbon', defaultTheme, addressLookup: {}, contactsExportIos: false, version: 3} as WorkspaceSettings, refuse: null as WorkspaceSettingsError | null, loads: 0, failLoad: false};
  const client: WorkspaceSettingsClient = {
    get: async () => { state.loads += 1; if (state.failLoad) throw new WorkspaceSettingsError('unavailable'); return state.settings; },
    update: async () => { throw new Error('the time zone is not changed here'); },
    setAddressLookup: async () => { throw new Error('address lookup is not changed here'); },
    setContactsExportIos: async () => { throw new Error('Add to Contacts is not changed here'); },
    setDefaultTheme: vi.fn(async (theme: string | null, version: number) => {
      if (state.refuse) throw state.refuse;
      if (version !== state.settings.version) throw new WorkspaceSettingsError('conflict');
      state.settings = {...state.settings, defaultTheme: theme, version: version + 1};
      return state.settings;
    }),
  };
  return {state, client};
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });

async function open(client: WorkspaceSettingsClient, onChanged = () => undefined) {
  await act(async () => root.render(<LanguageProvider preferred={['en-GB']}><WorkspaceDefaultTheme workspaceId="ws-1" themes={themes} client={client} onChanged={onChanged} /></LanguageProvider>));
}
const select = () => container.querySelector<HTMLSelectElement>('select');
const choose = async (value: string) => { await act(async () => { const field = select(); if (field) { field.value = value; field.dispatchEvent(new Event('change', {bubbles: true})); } }); };
// Names put into a sentence are wrapped in bidirectional isolates.
const status = () => container.querySelector('[role="status"]')?.textContent?.replace(/[\u2068\u2069]/g, '');
const save = async () => { await act(async () => { container.querySelector<HTMLFormElement>('form')?.requestSubmit(); }); };

describe('the workspace’s default theme (ADR 0047 §8)', () => {
  it('offers Original and each theme the workspace offers, with the current default chosen', async () => {
    const {client} = workspace('platform.themes:mae');
    await open(client);
    expect(container.querySelector('h2')?.textContent).toBe('Workspace default');
    expect(container.querySelector('label')?.textContent).toBe('Default theme');
    expect([...select()?.options ?? []].map(option => [option.value, option.textContent])).toEqual([['', 'Original'], ['platform.themes:tuga', 'Tuga'], ['platform.themes:mae', 'Mãe']]);
    expect(select()?.value).toBe('platform.themes:mae');
  });

  it('saves a choice against the version it read, says so, and has the shell read its themes again', async () => {
    const {state, client} = workspace();
    const onChanged = vi.fn();
    await open(client, onChanged);
    await choose('platform.themes:tuga');
    await save();
    expect(client.setDefaultTheme).toHaveBeenCalledWith('platform.themes:tuga', 3);
    expect(state.settings.defaultTheme).toBe('platform.themes:tuga');
    expect(status()).toContain('Tuga is now the workspace default.');
    expect(onChanged).toHaveBeenCalledTimes(1);
    // Original is the default's default: it is saved as no choice.
    await choose('');
    await save();
    expect(client.setDefaultTheme).toHaveBeenLastCalledWith(null, 4);
    expect(status()).toContain('Original is now the workspace default.');
  });

  it('keeps its confirmation when the shell rebuilds the page after a change', async () => {
    const {client} = workspace();
    await open(client);
    await choose('platform.themes:tuga');
    await save();
    // The shell reads its themes again and builds the page anew.
    act(() => root.unmount());
    root = createRoot(container);
    await open(client);
    expect(status()).toContain('Tuga is now the workspace default.');
    expect(select()?.value).toBe('platform.themes:tuga');
    // Focus was on Save, which the rebuild removed: it is on the section now.
    expect(document.activeElement).toBe(container.querySelector('h2'));
    // Once: opening the page later says nothing.
    act(() => root.unmount());
    root = createRoot(container);
    await open(client);
    expect(status()).toBe('');
  });

  it('says a default chosen earlier is not offered now', async () => {
    const {client} = workspace('example.gone:night');
    await open(client);
    expect(select()?.value).toBe('');
    expect(container.textContent).toContain('The default chosen earlier isn’t offered now, so members see Original.');
  });

  it('shows loading, then a failure with Try again', async () => {
    const {state, client} = workspace();
    state.failLoad = true;
    await open(client);
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('We couldn’t load the workspace default.');
    expect(select()).toBeNull();
    state.failLoad = false;
    await act(async () => { container.querySelector<HTMLButtonElement>('button')?.click(); });
    expect(select()).not.toBeNull();
  });

  it('explains each refusal on the field, and reads the settings again after a conflict', async () => {
    const {state, client} = workspace();
    await open(client);
    for (const [problem, message] of [
      ['denied', 'You don’t have permission to change the workspace default.'],
      ['invalid', 'That theme can’t be the workspace default.'],
      ['unavailable', 'We couldn’t save the workspace default. Try again.'],
    ] as const) {
      state.refuse = new WorkspaceSettingsError(problem);
      await choose('platform.themes:tuga');
      await save();
      expect(container.querySelector('.ui-field__error')?.textContent).toBe(message);
      expect(select()?.getAttribute('aria-invalid')).toBe('true');
    }
    // Someone changed the time zone meanwhile: the version moved on.
    state.refuse = null;
    state.settings = {...state.settings, version: 9};
    const loads = state.loads;
    await save();
    expect(container.querySelector('.ui-field__error')?.textContent).toBe('Someone changed the workspace’s settings since you opened this page. We’ve read them again: check the theme and save.');
    expect(state.loads).toBe(loads + 1);
    await choose('platform.themes:tuga');
    await save();
    expect(state.settings.defaultTheme).toBe('platform.themes:tuga');
  });
});

describe('the settings client', () => {
  const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

  it('reads the default theme, and changes it without naming the time zone', async () => {
    const fetcher = vi.fn<typeof fetch>().mockImplementation(async () => answer({time_zone: null, effective_time_zone: 'UTC', default_theme: 'platform.themes:tuga', version: 2}));
    const client = createWorkspaceSettingsClient('ws-1', fetcher);
    expect((await client.get()).defaultTheme).toBe('platform.themes:tuga');
    await client.setDefaultTheme(null, 2);
    const init = fetcher.mock.calls[1]?.[1];
    expect(init?.method).toBe('PUT');
    expect(JSON.parse(String(init?.body))).toEqual({default_theme: null, expected_version: 2});
    // A server that sends no default theme, or something else, means none.
    const none = createWorkspaceSettingsClient('ws-1', async () => answer({time_zone: null, effective_time_zone: 'UTC', default_theme: 7, version: 0}));
    expect((await none.get()).defaultTheme).toBeNull();
  });
});
