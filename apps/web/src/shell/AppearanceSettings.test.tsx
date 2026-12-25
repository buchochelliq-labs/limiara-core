// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {AppearanceProvider, appearanceRefreshMs} from '../themes/AppearanceProvider';
import type {AppearanceClient} from '../themes/server';
import {ORIGINAL} from '../themes/original';
import {readAppearance, writeAppearance, type Appearance} from '../themes/preference';
import {AppearanceSettingsPage} from './AppearanceSettings';

const device = vi.hoisted(() => ({inShell: false}));
vi.mock('../device/session', async importOriginal => ({...await importOriginal<typeof import('../device/session')>(), inDeviceShell: () => device.inShell}));

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const scope = {workspaceId: 'ws-1', userId: 'user-1'};
const tuga = {...ORIGINAL, id: 'platform.themes:tuga', plugin: 'platform.themes', name: 'tuga', label: 'Tuga', description: 'Green and red, with gold', light: {...ORIGINAL.light, primary: '#006b3c'}};

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  localStorage.clear();
});

async function open(offered = [tuga], client?: AppearanceClient) {
  await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
    <AppearanceProvider scope={scope} themes={{default: 'original', offered}} client={client}><AppearanceSettingsPage onNavigate={() => undefined} /></AppearanceProvider>
  </LanguageProvider>));
}

/** A workspace that keeps a member's appearance, and can be made to fail. */
function workspace(kept: Appearance | null = null) {
  const state = {kept, failing: false, saves: [] as Appearance[]};
  const client: AppearanceClient = {
    load: async () => state.kept,
    save: async appearance => {
      state.saves.push(appearance);
      if (state.failing) throw new Error('unavailable');
      state.kept = appearance;
    },
  };
  return {state, client};
}
const note = () => container.querySelector('.appearance__note-line')?.textContent;
const click = async (selector: string) => { await act(async () => { container.querySelector<HTMLElement>(selector)?.click(); }); };

const labels = (name: string) => [...container.querySelectorAll<HTMLInputElement>(`input[name="${name}"]`)].map(input => container.querySelector(`label[for="${input.id}"]`)?.textContent?.replace(/\s+/g, ' ').trim());
const themeSheet = () => document.querySelector('style[data-limiara-theme]')?.textContent ?? '';

describe('Settings → Appearance (ADR 0047 §8)', () => {
  it('offers the workspace default first, then each theme, and light or dark', async () => {
    await open();
    expect(container.querySelector('h1')?.textContent).toBe('Appearance');
    expect(labels('theme')).toEqual(['Original Workspace default', 'Tuga Green and red, with gold']);
    expect(labels('mode')).toEqual(['Use device setting', 'Light', 'Dark']);
    expect(container.querySelector<HTMLInputElement>('input[name="theme"][value=""]')?.checked).toBe(true);
    expect(container.querySelector<HTMLInputElement>('input[name="mode"][value="system"]')?.checked).toBe(true);
    // Original following the device needs no stylesheet: tokens.css holds it.
    expect(themeSheet()).toBe('');
  });

  it('applies a theme at once and keeps it on this device', async () => {
    await open();
    await act(async () => { container.querySelector<HTMLInputElement>('input[value="platform.themes:tuga"]')?.click(); });
    expect(themeSheet()).toContain('--theme-primary: #006b3c;');
    expect(readAppearance(scope)).toEqual({theme: 'platform.themes:tuga', mode: 'system'});
    await act(async () => { container.querySelector<HTMLInputElement>('input[name="mode"][value="dark"]')?.click(); });
    expect(themeSheet()).toContain('color-scheme: dark;');
    expect(readAppearance(scope)).toEqual({theme: 'platform.themes:tuga', mode: 'dark'});
  });

  it('shows plugin text as text', async () => {
    await open([{...tuga, label: '<img src=x onerror=alert(1)>'}]);
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain('<img src=x onerror=alert(1)>');
  });

  it('falls back to the default when the chosen theme is no longer offered', async () => {
    localStorage.setItem('limiara.appearance.ws-1.user-1', JSON.stringify({theme: 'example.gone:theme', mode: 'light'}));
    await open();
    expect(container.querySelector<HTMLInputElement>('input[name="theme"][value=""]')?.checked).toBe(true);
    expect(themeSheet()).toContain('color-scheme: light;');
    // The member's choice is kept, so it comes back if the theme does.
    expect(readAppearance(scope).theme).toBe('example.gone:theme');
  });

  describe('kept in the workspace', () => {
    it('follows the workspace’s copy in a browser where nothing was chosen', async () => {
      const {client} = workspace({theme: 'platform.themes:tuga', mode: 'light'});
      await open([tuga], client);
      expect(container.querySelector<HTMLInputElement>('input[value="platform.themes:tuga"]')?.checked).toBe(true);
      expect(container.querySelector<HTMLInputElement>('input[name="mode"][value="light"]')?.checked).toBe(true);
      expect(themeSheet()).toContain('--theme-primary: #006b3c;');
      // Following is not choosing: this browser still has no choice of its own.
      expect(localStorage.length).toBe(0);
    });

    it('follows a later change to the workspace’s copy when the page comes back (review on #428)', async () => {
      const {state, client} = workspace();
      await open([tuga], client);
      expect(container.querySelector<HTMLInputElement>('input[name="theme"][value=""]')?.checked).toBe(true);
      // A sync, or another device, changes the copy while this page is open.
      state.kept = {theme: 'platform.themes:tuga', mode: 'dark'};
      await act(async () => { window.dispatchEvent(new Event('focus')); });
      expect(container.querySelector<HTMLInputElement>('input[value="platform.themes:tuga"]')?.checked).toBe(true);
      expect(container.querySelector<HTMLInputElement>('input[name="mode"][value="dark"]')?.checked).toBe(true);
      expect(localStorage.length).toBe(0);
    });

    it('follows a later change to the workspace’s copy while the page stays open (review on #428)', async () => {
      vi.useFakeTimers({toFake: ['setInterval', 'clearInterval']});
      try {
        const {state, client} = workspace();
        await open([tuga], client);
        state.kept = {theme: 'platform.themes:tuga', mode: 'light'};
        await act(async () => { vi.advanceTimersByTime(appearanceRefreshMs); });
        expect(container.querySelector<HTMLInputElement>('input[value="platform.themes:tuga"]')?.checked).toBe(true);
      } finally {
        vi.useRealTimers();
      }
    });

    it('keeps a choice made here when the workspace’s copy is read again (review on #428)', async () => {
      const {state, client} = workspace();
      await open([tuga], client);
      await click('input[name="mode"][value="light"]');
      state.kept = {theme: 'platform.themes:tuga', mode: 'dark'};
      await act(async () => { window.dispatchEvent(new Event('focus')); });
      expect(container.querySelector<HTMLInputElement>('input[name="theme"][value=""]')?.checked).toBe(true);
      expect(container.querySelector<HTMLInputElement>('input[name="mode"][value="light"]')?.checked).toBe(true);
    });

    it('lets this browser’s own choice win', async () => {
      writeAppearance(scope, {theme: null, mode: 'light'});
      const {client} = workspace({theme: 'platform.themes:tuga', mode: 'dark'});
      await open([tuga], client);
      expect(container.querySelector<HTMLInputElement>('input[name="theme"][value=""]')?.checked).toBe(true);
      expect(container.querySelector<HTMLInputElement>('input[name="mode"][value="light"]')?.checked).toBe(true);
    });

    it('saves a choice to the workspace and says so', async () => {
      const {state, client} = workspace();
      await open([tuga], client);
      expect(note()).toBe('Your choice is saved to your workspace and kept in this browser. Another browser follows it until you choose there.');
      await click('input[value="platform.themes:tuga"]');
      expect(state.kept).toEqual({theme: 'platform.themes:tuga', mode: 'system'});
      expect(readAppearance(scope)).toEqual({theme: 'platform.themes:tuga', mode: 'system'});
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Saved to your workspace.');
      expect(container.querySelector('[role="alert"]')).toBeNull();
    });

    it('keeps the choice here when the workspace cannot be reached, and saves it on Try again', async () => {
      const {state, client} = workspace();
      state.failing = true;
      await open([tuga], client);
      await click('input[name="mode"][value="dark"]');
      expect(themeSheet()).toContain('color-scheme: dark;');
      expect(readAppearance(scope)).toEqual({theme: null, mode: 'dark'});
      const alert = container.querySelector('[role="alert"]');
      expect(alert?.textContent).toContain('Your choice is kept in this browser, but we couldn’t save it to your workspace.');
      device.inShell = true;
      act(() => root.unmount());
      root = createRoot(container);
      await open([tuga], client);
      await click('input[name="mode"][value="light"]');
      await click('input[name="mode"][value="dark"]');
      expect(container.querySelector('[role="alert"]')?.textContent).toContain('Your choice is kept on this device, but we couldn’t save it to your workspace.');
      device.inShell = false;
      state.failing = false;
      await click('[role="alert"] button');
      expect(state.kept).toEqual({theme: null, mode: 'dark'});
      expect(container.querySelector('[role="alert"]')).toBeNull();
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Saved to your workspace.');
    });

    it('sends one save at a time, so an older choice never lands after a newer one', async () => {
      const started: {appearance: Appearance; finish: () => void}[] = [];
      const client: AppearanceClient = {
        load: async () => null,
        save: appearance => new Promise<void>(finish => { started.push({appearance, finish}); }),
      };
      await open([tuga], client);
      await click('input[value="platform.themes:tuga"]');
      await click('input[name="mode"][value="dark"]');
      await click('input[name="mode"][value="light"]');
      // Only the first is on its way; the page does not claim the rest are saved.
      expect(started.map(save => save.appearance)).toEqual([{theme: 'platform.themes:tuga', mode: 'system'}]);
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Saving to your workspace…');
      await act(async () => { started[0]?.finish(); });
      // Then the latest choice only: the one in between is never sent.
      expect(started.map(save => save.appearance).slice(1)).toEqual([{theme: 'platform.themes:tuga', mode: 'light'}]);
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Saving to your workspace…');
      await act(async () => { started[1]?.finish(); });
      expect(started).toHaveLength(2);
      expect(container.querySelector('[role="status"]')?.textContent).toBe('Saved to your workspace.');
    });

    it('says so for a device in a synced workspace', async () => {
      device.inShell = true;
      try {
        const {client} = workspace();
        await open([tuga], client);
        expect(note()).toBe('Your choice is saved to your workspace and kept on this device. Another device follows it until you choose there.');
      } finally {
        device.inShell = false;
      }
    });

    it('says the choice stays in this browser when there is no workspace copy', async () => {
      await open();
      expect(note()).toBe('Your choice is kept in this browser only, for this workspace.');
      await click('input[value="platform.themes:tuga"]');
      expect(container.querySelector('[role="status"]')?.textContent).toBe('');
    });
  });
});

describe('the native chrome (ADR 0047 §7)', () => {
  const sent = () => (globalThis.fetch as ReturnType<typeof vi.fn>).mock.calls.filter(([url]) => url === '/api/device/appearance');
  beforeEach(() => { vi.stubGlobal('fetch', vi.fn(async () => new Response(null, {status: 204}))); });
  afterEach(() => { vi.unstubAllGlobals(); device.inShell = false; });

  it('hands the theme to the device shell when it changes', async () => {
    device.inShell = true;
    await open([tuga]);
    await click('input[value="platform.themes:tuga"]');
    const bodies = sent().map(([, init]) => JSON.parse((init as RequestInit).body as string) as {mode: string; light: {primary: string}});
    expect(bodies.at(-1)).toEqual(expect.objectContaining({mode: 'system', light: expect.objectContaining({primary: '#006b3c'})}));
  });

  it('sends nothing in a browser', async () => {
    await open([tuga]);
    await click('input[value="platform.themes:tuga"]');
    expect(sent()).toHaveLength(0);
  });
});
