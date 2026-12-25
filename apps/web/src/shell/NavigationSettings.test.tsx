// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it} from 'vitest';
import {NavigationContext, readNavigationApp, writeNavigationApp, type NavigationApp} from '../device/navigation';
import {LanguageProvider} from '../i18n';
import {NavigationSettingsPage} from './NavigationSettings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root | undefined;
let container: HTMLDivElement;
afterEach(() => { act(() => root?.unmount()); container.remove(); window.localStorage.clear(); });

async function mount(apps: NavigationApp[]) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => { root?.render(<LanguageProvider><NavigationContext.Provider value={{apps: async () => apps, open: async () => true}}><NavigationSettingsPage onNavigate={() => undefined} /></NavigationContext.Provider></LanguageProvider>); });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
}
const choices = () => Array.from(container.querySelectorAll('label'));
const chosen = () => choices().find(item => item.querySelector('input')?.checked)?.textContent;

describe('Settings, Navigation app', () => {
  it('shows and changes the app kept on this phone, or asks again', async () => {
    writeNavigationApp('waze');
    await mount(['apple', 'waze']);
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
    await mount(['apple', 'waze']);
    expect(chosen()).toBe('Ask me next time');
  });
});
