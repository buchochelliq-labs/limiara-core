// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {AppearanceProvider} from '../themes/AppearanceProvider';
import {ORIGINAL} from '../themes/original';
import {readAppearance} from '../themes/preference';
import {AppearanceSettingsPage} from './AppearanceSettings';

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

async function open(offered = [tuga]) {
  await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
    <AppearanceProvider scope={scope} themes={{default: 'original', offered}}><AppearanceSettingsPage onNavigate={() => undefined} /></AppearanceProvider>
  </LanguageProvider>));
}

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
});
