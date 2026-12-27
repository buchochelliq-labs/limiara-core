// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import {DeviceMapError, type DeviceMapClient} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {NavigationContext, readNavigationApp, writeNavigationApp, type NavigationApp} from '../device/navigation';
import {LanguageProvider} from '../i18n';
import {NavigationSettingsPage} from './NavigationSettings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined;
let container: HTMLDivElement;
afterEach(() => { act(() => root?.unmount()); container.remove(); window.localStorage.clear(); });

async function mount(apps: NavigationApp[], map: Partial<DeviceMapClient> | null = null) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => { root?.render(<LanguageProvider><DeviceMapContext.Provider value={map as DeviceMapClient | null}><NavigationContext.Provider value={{apps: async () => apps, open: async () => true}}><NavigationSettingsPage onNavigate={() => undefined} /></NavigationContext.Provider></DeviceMapContext.Provider></LanguageProvider>); });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
}
const choices = () => Array.from(container.querySelectorAll('label'));
const chosen = () => choices().find(item => item.querySelector('input')?.checked)?.textContent;

describe('Settings, Navigation app', () => {
  it('shows and changes the app kept on this phone, or asks again', async () => {
    writeNavigationApp('waze');
    await mount([{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}]);
    expect(choices().map(item => item.textContent)).toEqual(['Apple Maps', 'Waze', 'Ask me next time']);
    expect(chosen()).toBe('Waze');
    await act(async () => { choices()[0]?.querySelector('input')?.click(); });
    expect(readNavigationApp()).toBe('apple');
    expect(container.querySelector('[role="status"]')?.textContent).toContain('Saved on this phone');
    await act(async () => { choices()[2]?.querySelector('input')?.click(); });
    expect(readNavigationApp()).toBeNull();
  });

  it('says that the member is asked when the kept app is gone', async () => {
    writeNavigationApp('google');
    await mount([{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}]);
    expect(chosen()).toBe('Ask me next time');
  });

  it('takes back the yes to sending where the phone is, and gives it again', async () => {
    let allowed = true;
    const map = {ways: vi.fn(async () => ({allowed, company: 'Mapmakers'})), allowWays: vi.fn(async (next: boolean) => { allowed = next; })};
    await mount([{id: 'apple', name: 'Apple Maps'}], map);
    const ways = () => container.querySelector<HTMLInputElement>('input[role="switch"]');
    const flip = () => act(async () => { ways()?.click(); await new Promise(resolve => setTimeout(resolve, 10)); });
    expect(ways()?.checked).toBe(true);
    expect(container.textContent?.replace(/[\u2066-\u2069]/g, '')).toContain('sends where it is and the address to Mapmakers');
    await flip();
    expect(map.allowWays).toHaveBeenCalledWith(false);
    expect(ways()?.checked).toBe(false);
    expect(container.querySelector('[role="status"]')?.textContent).toContain('Saved on this phone');
    // Not kept: the switch shows what the shell has.
    map.allowWays.mockRejectedValueOnce(new DeviceMapError('failed'));
    await flip();
    expect(ways()?.checked).toBe(false);
    expect(container.querySelector('[role="status"]')?.textContent).toContain('could not keep your choice');
    expect(container.querySelector('[role="status"]')?.textContent).not.toContain('may be on again');
    // A no counts at once, and may not last when it could not be kept.
    await flip();
    expect(ways()?.checked).toBe(true);
    map.allowWays.mockImplementationOnce(async () => { allowed = false; throw new DeviceMapError('failed'); });
    await flip();
    expect(ways()?.checked).toBe(false);
    expect(container.querySelector('[role="status"]')?.textContent).toContain('it may be on again the next time you open the app');
  });

  it('offers no such yes where the phone draws no map', async () => {
    await mount([{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}], {ways: async () => null});
    expect(container.querySelector('input[role="switch"]')).toBeNull();
  });
});
