// @vitest-environment happy-dom
import {readFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, type QuickAction} from '../objects/api';
import en from '../locales/en.json';
import pt from '../locales/pt.json';
import {AppShell} from './AppShell';
import {loadShellContext, shellFixture} from './data';

// What members read: no made-up role, no button that does nothing, and no
// technical name where the thing has one of its own.
const device = vi.hoisted(() => ({inShell: false}));
vi.mock('../device/session', async importOriginal => ({...await importOriginal<typeof import('../device/session')>(), inDeviceShell: () => device.inShell}));

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { device.inShell = false; act(() => root.unmount()); container.remove(); window.localStorage.clear(); vi.unstubAllGlobals(); });

const settle = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const words = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const show = async (route: string, client = createFixtureObjectsClient(), onNavigate: (route: string) => void = () => undefined) => {
  await act(async () => { root.render(<AppShell model={{...shellFixture('ready'), apps: []}} route={route} onNavigate={onNavigate} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={client} />); });
  await settle();
};
const press = async (element: Element | null | undefined) => { if (!element) throw new Error('nothing to press'); await act(async () => { (element as HTMLElement).click(); }); await settle(); };
const button = (name: string) => [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name);

describe('the member’s menu', () => {
  it('gives nobody a role the server did not say', async () => {
    const answers: Record<string, unknown> = {'/api/v1/workspaces': {data: []}, '/api/v1/me': {user: {id: 'u1', display_name: 'Ana Costa'}}};
    vi.stubGlobal('fetch', async (path: string) => new Response(JSON.stringify(answers[path]), {headers: {'content-type': 'application/json'}}));
    expect((await loadShellContext()).user).toEqual({id: 'u1', displayName: 'Ana Costa'});
    await show('/settings');
    await press(container.querySelector('.user-menu__trigger'));
    expect(words()).not.toContain('Administrator');
  });

  it('opens the member’s own details', async () => {
    const navigate = vi.fn();
    await show('/settings', undefined, navigate);
    await press(container.querySelector('.user-menu__trigger'));
    await press(button('Your details'));
    expect(navigate).toHaveBeenCalledWith('/users/local-user');
    expect(container.querySelector('.user-menu__popover')).toBeNull();
  });
});

describe('the words of the settings', () => {
  it('name the page that opens, and no browser in the app', () => {
    for (const [catalogue, browser] of [[en, /browser/], [pt, /navegador/]] as const) {
      const text = catalogue as Record<string, string>;
      expect(text['shell.launcher.manage']).toBe(text['settings.title']);
      expect(text['settings.language.description']).not.toMatch(browser);
      expect(text['settings.appearance.description']).not.toMatch(browser);
      expect(text['settings.appearance.save_failed']).not.toMatch(browser);
      expect(text['shell.apps.not_saved']).not.toMatch(browser);
      expect(text['objects.form.related_object']).not.toMatch(/object|objeto/);
    }
  });

  it('say where a choice is kept, the browser or the device, as its page does', async () => {
    const descriptions = () => [...container.querySelectorAll('.settings-links a, .settings-links button')].map(item => item.textContent ?? '').filter(text => /^(Language|Appearance)/.test(text));
    await show('/settings');
    expect(descriptions().join(' ')).toContain('The language the app uses in this browser');
    expect(descriptions().join(' ')).toContain('The theme, and light or dark, in this browser');
    device.inShell = true;
    await show('/settings');
    expect(descriptions().join(' ')).toContain('The language the app uses on this device');
    expect(descriptions().join(' ')).toContain('The theme, and light or dark, on this device');
  });

  it('do not say on the iPhone that local workspaces have no backup', () => {
    const plist = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '../../../device-shell/src-tauri/Settings.bundle/Root.plist'), 'utf8');
    expect(plist).toContain('Local workspaces live only on this iPhone. To keep a copy, open one and turn on its backups.');
    expect(plist).not.toContain('with no backup');
  });
});

describe('a record’s history', () => {
  const page = async (actions: Partial<QuickAction>[]) => {
    const client = createFixtureObjectsClient();
    const [record] = (await client.listRecords('custom:project', {})).records;
    vi.spyOn(client, 'quickActions').mockResolvedValue(actions.map((action, position) => ({kind: 'update', position, fields: [], presets: [], version: 1, ...action} as unknown as QuickAction)));
    vi.spyOn(client, 'history').mockResolvedValue({entries: [{id: 'h1', event: 'updated', field: 'name', oldValue: 'A', newValue: 'B', oldUser: null, newUser: null, changedBy: null, changedAt: '2026-12-25T09:00:00Z', source: {kind: 'quick_action', detail: 'on_my_way'}}], related: {}, nextCursor: null} as unknown as Awaited<ReturnType<typeof client.history>>);
    const describe = client.describe.bind(client);
    vi.spyOn(client, 'describe').mockImplementation(async (...args) => ({...await describe(...args), trackHistory: true}));
    await show(`/o/custom:project/${record?.id ?? ''}`, client);
  };

  it('names a quick action by its label', async () => {
    await page([{name: 'on_my_way', label: 'On my way'}]);
    expect(words()).toContain('via quick action On my way');
    expect(words()).not.toContain('on_my_way');
  });

  it('names no action the member is not told of', async () => {
    await page([]);
    expect(words()).toContain('via quick action');
    expect(words()).not.toContain('on_my_way');
  });
});
