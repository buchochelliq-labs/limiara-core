// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {AppShell} from './AppShell';
import {shellFixture} from './data';
import {homeTabId, tabPreferenceKey} from './tabLayout';
import type {NavigationContribution, ShellViewModel} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let phone = true;
let root: Root | undefined;
let container: HTMLDivElement | undefined;

beforeEach(() => {
  phone = true;
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: phone && query.includes('48rem'), media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as MediaQueryList);
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  container = undefined;
  window.localStorage.clear();
  vi.restoreAllMocks();
});

// Areas a workspace's plugins might contribute; the bar knows none of them.
const contributed: NavigationContribution[] = ['Quotes', 'Invoices', 'Visits', 'Stock', 'Vans'].map((label, index) => ({id: `example.area:${label.toLowerCase()}`, label, route: `/o/example.area:${label.toLowerCase()}`, icon: 'cube', order: 2000 + index}));

function model(extra: NavigationContribution[] = contributed): ShellViewModel {
  const base = shellFixture('ready');
  return {...base, apps: [], navigation: [...base.navigation, ...extra]};
}

async function mount(shell: ShellViewModel, route = '/', onNavigate = vi.fn(), objectsClient = createFixtureObjectsClient()) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(<AppShell model={shell} route={route} onNavigate={onNavigate} onWorkspaceChange={vi.fn()} onRetry={vi.fn()} objectsClient={objectsClient} />);
  });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  return {onNavigate};
}

const text = (element: Element | null | undefined) => (element?.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const bar = () => container?.querySelector<HTMLElement>('nav.tab-bar');
const tabs = () => Array.from(bar()?.querySelectorAll('.tab-bar__label') ?? []).map(text);
const button = (name: string) => Array.from(container?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(item => (item.getAttribute('aria-label')?.replace(/[\u2068\u2069]/g, '') ?? text(item)) === name);
const row = (name: string) => Array.from(container?.querySelectorAll<HTMLElement>('.more-tab__row') ?? []).find(item => text(item.querySelector('strong')) === name);
const storedKey = () => tabPreferenceKey({workspaceId: shellFixture('ready').activeWorkspaceId});
const click = (target: Element | undefined | null) => act(async () => { (target as HTMLElement).click(); });

describe('the phone tab bar', () => {
  it('makes room for two lines only for a long name of several words', async () => {
    await mount(model());
    expect(bar()?.hasAttribute('data-two-lines')).toBe(false);
    act(() => root?.unmount());
    container?.remove();
    await mount(model([{...contributed[0] as NavigationContribution, label: 'Potenciais clientes'}]));
    expect(bar()?.hasAttribute('data-two-lines')).toBe(true);
  });

  it('shows home and the first contributed areas, then More, in a labelled nav', async () => {
    await mount(model());
    expect(bar()?.getAttribute('aria-label')).toBe('Tab bar');
    expect(tabs()).toEqual(['Home', 'People', 'Organisations', 'Quotes', 'More']);
  });

  it('draws whatever the navigation contributes, not a list of its own', async () => {
    await mount(model([{id: 'other.plugin:boats', label: 'Boats', route: '/o/other.plugin:boats', icon: 'cube'}]));
    expect(tabs()).toEqual(['Home', 'People', 'Organisations', 'Boats']);
  });

  it('marks the active tab, and More for a page of an area it holds', async () => {
    await mount(model(), '/o/example.area:quotes');
    expect(text(bar()?.querySelector('[aria-current="page"]'))).toBe('Quotes');
    act(() => root?.unmount());
    container?.remove();
    await mount(model(), '/o/example.area:stock');
    expect(text(bar()?.querySelector('[aria-current="page"]'))).toBe('More');
  });

  it('opens a tab through the shell navigation', async () => {
    const {onNavigate} = await mount(model());
    await click(bar()?.querySelector('[data-tab="more"]'));
    expect(onNavigate).toHaveBeenCalledWith('/more');
  });

  it('is not drawn on a wide layout', async () => {
    phone = false;
    await mount(model());
    expect(bar()).toBeNull();
    expect(container?.querySelector('.shell')?.hasAttribute('data-tab-bar')).toBe(false);
  });

  // Marks the shell while the bar is drawn, so bottom-sticky content such as a
  // form's actions can sit above it (by --shell-bottom-inset, in the CSS).
  it('marks the shell while it is drawn', async () => {
    await mount(model());
    expect(container?.querySelector('.shell')?.getAttribute('data-tab-bar')).toBe('shown');
  });

  it('uses the order stored on this device', async () => {
    window.localStorage.setItem(storedKey(), JSON.stringify(['example.area:vans', homeTabId, 'gone']));
    await mount(model());
    expect(tabs()).toEqual(['Vans', 'Home', 'People', 'Organisations', 'More']);
  });
});

describe('More and Edit tabs', () => {
  it('lists the areas the bar leaves out, then the recycle bin, Settings and Edit tabs', async () => {
    await mount(model(), '/more');
    expect(container?.querySelector('h1')?.textContent).toBe('More');
    const rows = Array.from(container?.querySelectorAll('.more-tab__row strong') ?? []).map(text);
    expect(rows).toEqual(['Invoices', 'Visits', 'Stock', 'Vans', 'Recycle bin', 'Settings', 'Edit tabs']);
    const find = container?.querySelector<HTMLInputElement>('.more-tab__find input');
    expect(find?.placeholder).toBe('Find an area');
  });

  it('reorders with Move up and Move down, swaps an area in, and keeps the choice on Done', async () => {
    await mount(model(), '/more');
    await click(row('Edit tabs'));
    const dialog = container?.querySelector('[role="dialog"]');
    expect(text(dialog?.querySelector('h2'))).toBe('Edit tabs');
    expect(text(dialog?.querySelector('h3'))).toBe('In the tab bar · 4 of 4');
    expect(button('Move Home up')?.disabled).toBe(true);
    await click(button('Move Home down'));
    expect(Array.from(dialog?.querySelectorAll('.edit-tabs__list .edit-tabs__label') ?? []).map(text)).toEqual(['People', 'Home', 'Organisations', 'Quotes']);
    await click(button('Move Organisations up'));
    await click(button('Put Vans in the tab bar in place of Quotes'));
    await click(button('Done'));
    expect(container?.querySelector('[role="dialog"]')).toBeNull();
    expect(tabs()).toEqual(['People', 'Organisations', 'Home', 'Vans', 'More']);
    const [people, organisations] = shellFixture('ready').navigation.map(item => item.id);
    expect(JSON.parse(window.localStorage.getItem(storedKey()) ?? '[]')).toEqual([people, organisations, homeTabId, 'example.area:vans']);
  });

  it('leaves the bar as it was on Cancel', async () => {
    await mount(model(), '/more');
    await click(row('Edit tabs'));
    await click(button('Move Home down'));
    await click(button('Cancel'));
    expect(tabs()).toEqual(['Home', 'People', 'Organisations', 'Quotes', 'More']);
    expect(window.localStorage.getItem(storedKey())).toBeNull();
  });
});

describe('Edit tabs in Settings', () => {
  const settingsLink = (name: string) => Array.from(container?.querySelectorAll<HTMLElement>('.settings-links button, .settings-links a') ?? []).find(item => text(item.querySelector('strong')) === name);
  const boats: NavigationContribution[] = [{id: 'other.plugin:boats', label: 'Boats', route: '/o/other.plugin:boats', icon: 'cube'}];

  it('is offered on a phone whose areas all fit, and keeps the new order', async () => {
    await mount(model(boats), '/settings');
    expect(tabs()).toEqual(['Home', 'People', 'Organisations', 'Boats']);
    await click(settingsLink('Edit tabs'));
    const dialog = container?.querySelector('[role="dialog"]');
    expect(text(dialog?.querySelector('h2'))).toBe('Edit tabs');
    expect(Array.from(dialog?.querySelectorAll('h3') ?? []).map(text)).toEqual(['In the tab bar · 4 of 5']);
    expect(text(dialog)).not.toContain('Always last');
    await click(button('Move Boats up'));
    await click(button('Done'));
    expect(container?.querySelector('[role="dialog"]')).toBeNull();
    expect(tabs()).toEqual(['Home', 'People', 'Boats', 'Organisations']);
    const [people, organisations] = shellFixture('ready').navigation.map(item => item.id);
    expect(JSON.parse(window.localStorage.getItem(storedKey()) ?? '[]')).toEqual([homeTabId, people, 'other.plugin:boats', organisations]);
    expect(text(container?.querySelector('[role="status"]'))).toBe('Tab bar saved on this device.');
  });

  it('is offered in Settings when areas overflow into More too', async () => {
    await mount(model(), '/settings');
    await click(settingsLink('Edit tabs'));
    expect(text(container?.querySelector('[role="dialog"] h3'))).toBe('In the tab bar · 4 of 4');
  });

  it('is not offered on a wide layout, which has no tab bar', async () => {
    phone = false;
    await mount(model(boats), '/settings');
    expect(settingsLink('Edit tabs')).toBeUndefined();
  });
});

describe('the recycle bin in the menus (ADR 0056 §2)', () => {
  const engine = contributed;
  const none = (): ShellViewModel => ({...shellFixture('ready'), apps: [], navigation: []});
  const link = (root: Element | null | undefined) => Array.from(root?.querySelectorAll('a[href="/recycle-bin"]') ?? []);

  it('is in More beside Settings, never a tab', async () => {
    const {onNavigate} = await mount(model(engine), '/more');
    const names = Array.from(container?.querySelectorAll('.more-tab__row strong') ?? []).map(text);
    expect(names.indexOf('Settings') - names.indexOf('Recycle bin')).toBe(1);
    expect(tabs()).not.toContain('Recycle bin');
    await click(row('Recycle bin'));
    expect(onNavigate).toHaveBeenCalledWith('/recycle-bin');
  });

  it('is in the menu of a wide screen just before Settings, and marked when open', async () => {
    phone = false;
    await mount(model(engine), '/recycle-bin');
    const bottom = container?.querySelector('.shell-nav__bottom');
    expect(Array.from(bottom?.querySelectorAll('a') ?? []).map(item => item.getAttribute('href'))).toEqual(['/recycle-bin', '/settings']);
    expect(link(bottom)[0]?.getAttribute('aria-current')).toBe('page');
  });

  it('is not offered to a member who can read no object', async () => {
    await mount(none(), '/more', vi.fn(), {...createFixtureObjectsClient(), listObjects: async () => ({objects: [], canManage: false})});
    expect(row('Recycle bin')).toBeUndefined();
    expect(row('Settings')).toBeDefined();
  });
});
