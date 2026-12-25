// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {DashboardCardsError, type DashboardCardsClient, type WorkspaceCardsClient} from '../today/api';
import {AppShell} from './AppShell';
import {appPreferenceKey} from './apps';
import {shellFixture} from './data';
import type {AppContribution, ShellViewModel} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// Whether the page is the device app's web view; the server's otherwise.
const device = vi.hoisted(() => ({inShell: false}));
vi.mock('../device/session', async importOriginal => ({...await importOriginal<typeof import('../device/session')>(), inDeviceShell: () => device.inShell}));

let root: Root | undefined;
let container: HTMLDivElement | undefined;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  container = undefined;
  window.localStorage.clear();
  device.inShell = false;
});

const sales: AppContribution = {id: 'platform.sales:sales', label: 'Sales', description: 'Leads, opportunities and pipeline', icon: 'sales', items: [
  {id: 'objects.platform.sales:lead', kind: 'object', label: 'Leads', route: '/o/platform.sales:lead', object: 'platform.sales:lead'},
  {id: 'objects.platform.sales:opportunity.board', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity?view=board', object: 'platform.sales:opportunity', view: 'board'},
  {id: 'reports', kind: 'reports', label: 'Reports', route: '/reports'},
]};
const service: AppContribution = {id: 'example.service:service', label: 'Service', icon: 'service', items: [
  {id: 'objects.example.service:job', kind: 'object', label: 'Jobs', route: '/o/example.service:job', object: 'example.service:job'},
]};

function model(apps: AppContribution[]): ShellViewModel {
  const base = shellFixture('ready');
  return {...base, apps, navigation: [
    ...base.navigation,
    {id: 'objects.platform.sales:lead', label: 'Leads', route: '/o/platform.sales:lead', icon: 'cube', order: 1000},
    {id: 'objects.example.service:job', label: 'Jobs', route: '/o/example.service:job', icon: 'cube', order: 1001},
  ]};
}

async function mount(shell: ShellViewModel, route = '/', onNavigate = vi.fn(), dashboardCardsClient?: DashboardCardsClient, workspaceCardsClient?: WorkspaceCardsClient) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const client = createFixtureObjectsClient();
  await act(async () => {
    root?.render(<AppShell model={shell} route={route} onNavigate={onNavigate} onWorkspaceChange={vi.fn()} onRetry={vi.fn()} objectsClient={client} dashboardCardsClient={dashboardCardsClient} workspaceCardsClient={workspaceCardsClient} />);
  });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  const rerender = async (next: string) => {
    await act(async () => {
      root?.render(<AppShell model={shell} route={next} onNavigate={onNavigate} onWorkspaceChange={vi.fn()} onRetry={vi.fn()} objectsClient={client} dashboardCardsClient={dashboardCardsClient} workspaceCardsClient={workspaceCardsClient} />);
    });
  };
  return {onNavigate, rerender};
}

// Labels inside messages are isolated (ADR 0042 §9); the marks are not part of the text compared.
const text = (element: Element | null | undefined) => (element?.textContent ?? '').replace(/[\u2068\u2069]/g, '');
// The tooltip label names each rail item; a caption may also sit under its icon.
const rail = () => Array.from(container?.querySelectorAll<HTMLElement>('.shell-rail .shell-nav__link .shell-nav__label') ?? []).map(text);
const switcher = () => container?.querySelector<HTMLButtonElement>('.shell-topbar .app-switcher__button');
const key = (target: Element, name: string) => act(async () => { target.dispatchEvent(new KeyboardEvent('keydown', {key: name, bubbles: true})); });

describe('apps in the shell (ADR 0041 §6)', () => {
  it('keeps the shell as it was when no app is contributed', async () => {
    await mount({...shellFixture('ready'), apps: []});
    expect(switcher()).toBeNull();
    expect(rail()).toEqual(['Features', 'Home', 'People', 'Organisations', 'Recycle bin', 'Settings']);
  });

  it('shows only the current app in the rail, its name in the top bar and on its home', async () => {
    await mount(model([sales, service]));
    expect(switcher()?.textContent).toContain('Sales');
    expect(switcher()?.getAttribute('aria-haspopup')).toBe('menu');
    expect(rail()).toEqual(['Home', 'Leads', 'Opportunities board', 'Reports', 'Recycle bin', 'Settings']);
    expect(container?.querySelector('.page-header__breadcrumb')?.textContent).toBe('Sales');
    expect(container?.querySelector('#home-apps-heading')?.textContent).toContain('Sales');
    // Nothing from an app the member was not given.
    expect(container?.textContent).not.toContain('Jobs');
    // Without cards, the home lists the app's items and promises nothing more.
    expect(container?.querySelector('.today-cards')).toBeNull();
    expect(container?.querySelectorAll('#home-apps-heading + ul li')).toHaveLength(3);
  });

  it('opens an app on its Today: the cards it offers, next first, then its items', async () => {
    const withCards: AppContribution = {...sales, cards: [
      {id: 'platform.sales:new_leads_this_week', plugin: 'platform.sales', label: 'New leads this week', presentation: 'count', route: '/o/platform.sales:lead'},
      {id: 'platform.sales:gone', plugin: 'platform.sales', label: 'Gone', presentation: 'list', route: null},
      {id: 'platform.sales:next_call', plugin: 'platform.sales', label: 'Next call', presentation: 'next', route: null},
    ]};
    const cards: DashboardCardsClient = {card: vi.fn(async (id: string) => {
      if (id === 'platform.sales:new_leads_this_week') return {presentation: 'count' as const, count: 4};
      if (id === 'platform.sales:next_call') return {presentation: 'next' as const, record: null};
      throw new DashboardCardsError('missing');
    })};
    await mount(model([withCards, service]), '/', vi.fn(), cards);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    const headings = Array.from(container?.querySelectorAll('.today-card h2') ?? []).map(text);
    expect(headings).toEqual(['Next call', 'New leads this week']);
    expect(container?.querySelector('.today-count__value')?.textContent).toBe('4');
    // The items stay reachable after the cards.
    const items = container?.querySelector('#home-apps-heading');
    expect(text(items)).toBe('In Sales');
    expect(container?.querySelector('.today-cards')?.compareDocumentPosition(items as Node)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it('offers adding reports for everyone only to members who manage reports, and never in the device app', async () => {
    const workspaceCards: WorkspaceCardsClient = {add: vi.fn(async () => undefined), remove: vi.fn(async () => undefined)};
    const managing = (shell: ShellViewModel): ShellViewModel => ({...shell, permissions: [...shell.permissions, 'reports.manage']});
    const customise = () => container?.querySelector<HTMLButtonElement>('.today-toolbar button');
    const openCustomise = async () => {
      await act(async () => { customise()?.click(); });
      await act(async () => { Array.from(container?.querySelectorAll<HTMLButtonElement>('.today-editbar button') ?? []).find(button => button.textContent === 'Add widget')?.click(); });
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    };
    // Sales declares no cards: a member who manages reports can still add the first.
    await mount(managing(model([sales])), '/', vi.fn(), undefined, workspaceCards);
    await openCustomise();
    expect(text(document.querySelector('.today-workspace-cards h3'))).toBe('Reports for everyone');
    act(() => root?.unmount());
    container?.remove();
    // Without reports.manage, a member still makes widgets of their own (ADR 0048 §5), but adds no reports for everyone.
    await mount(model([sales]), '/', vi.fn(), undefined, workspaceCards);
    await openCustomise();
    expect(text(document.querySelector('.today-own-widgets h3'))).toBe('Your widgets');
    expect(document.querySelector('.today-workspace-cards')).toBeNull();
    act(() => root?.unmount());
    container?.remove();
    // The device app has no reports to add and refuses the routes.
    device.inShell = true;
    await mount(managing(model([sales])), '/', vi.fn(), undefined, workspaceCards);
    await openCustomise();
    expect(document.querySelector('.today-own-widgets')).not.toBeNull();
    expect(document.querySelector('.today-workspace-cards')).toBeNull();
  });

  it('opens on the device choice, then the member default', async () => {
    window.localStorage.setItem(appPreferenceKey('default', {workspaceId: shellFixture('ready').activeWorkspaceId, memberId: 'local-user'}), service.id);
    await mount(model([sales, service]));
    expect(switcher()?.textContent).toContain('Service');
    act(() => root?.unmount());
    window.localStorage.setItem(appPreferenceKey('device', {workspaceId: shellFixture('ready').activeWorkspaceId, memberId: 'local-user'}), sales.id);
    await mount(model([sales, service]));
    expect(switcher()?.textContent).toContain('Sales');
  });

  it('switches app for a deep link to an object the current app lacks, without changing the default', async () => {
    const {rerender} = await mount(model([sales, service]));
    await rerender('/o/example.service:job/job-1');
    expect(switcher()?.textContent).toContain('Service');
    expect(rail()).toContain('Jobs');
    // Back home, the visit stays in that app; nothing was stored.
    await rerender('/');
    expect(switcher()?.textContent).toContain('Service');
    expect(window.localStorage.length).toBe(0);
  });

  it('is a keyboard menu marking the current app and the default, and keeps a default', async () => {
    const {onNavigate} = await mount(model([sales, service]));
    const button = switcher();
    if (!button) throw new Error('no switcher');
    await key(button, 'ArrowDown');
    const menu = container?.querySelector('[role="menu"]');
    expect(menu).not.toBeNull();
    const entries = () => Array.from(container?.querySelectorAll<HTMLElement>('[role="menu"] [role^="menuitem"]') ?? []);
    expect(document.activeElement?.textContent).toContain('Sales');
    expect(document.activeElement?.getAttribute('aria-checked')).toBe('true');
    expect(document.activeElement?.textContent).toContain('Current');
    expect(document.activeElement?.textContent).toContain('Your default');
    await key(document.activeElement as Element, 'ArrowDown');
    expect(document.activeElement?.textContent).toContain('Service');
    expect(entries().map(text)).toContain('Make Service my default');
    await key(document.activeElement as Element, 'End');
    expect(document.activeElement?.textContent).toBe('or only on this device');
    // The footer names the app last in focus, not the footer itself.
    expect(entries().map(text)).toContain('Make Service my default');
    await key(document.activeElement as Element, 'Home');
    expect(document.activeElement?.textContent).toContain('Sales');
    await key(document.activeElement as Element, 'ArrowUp');
    expect(document.activeElement?.textContent).toBe('or only on this device');
    await key(document.activeElement as Element, 'Escape');
    expect(container?.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(button);

    // Make Service the default from the menu.
    await act(async () => { button.click(); });
    await key(document.activeElement as Element, 'ArrowDown');
    const make = entries().find(entry => text(entry) === 'Make Service my default');
    expect(make).toBeDefined();
    await act(async () => { make?.click(); });
    const stored = appPreferenceKey('default', {workspaceId: shellFixture('ready').activeWorkspaceId, memberId: 'local-user'});
    expect(window.localStorage.getItem(stored)).toBe(service.id);

    // Choosing an app switches to its home.
    const serviceEntry = entries().find(entry => entry.textContent?.includes('Service'));
    await act(async () => { serviceEntry?.click(); });
    expect(onNavigate).toHaveBeenCalledWith('/');
    expect(switcher()?.textContent).toContain('Service');
  });
});

describe('Settings → Open the app in', () => {
  const route = '/settings/opening-app';
  const scope = {workspaceId: shellFixture('ready').activeWorkspaceId, memberId: 'local-user'};
  const radios = () => Array.from(container?.querySelectorAll<HTMLInputElement>('main input[type="radio"]') ?? []);
  const named = (name: string) => radios().find(radio => text(container?.querySelector(`label[for="${radio.id}"]`)).includes(name));
  const link = () => container?.querySelector<HTMLAnchorElement>(`main a[href="${route}"]`);
  const choose = (name: string) => act(async () => { named(name)?.click(); });

  it('is in Settings, saying what opens now, only when there is more than one app', async () => {
    const {onNavigate} = await mount(model([sales, service]), '/settings');
    expect(text(link())).toBe('Open the app inWhat you see first. Now: Sales');
    await act(async () => { link()?.click(); });
    expect(onNavigate).toHaveBeenCalledWith(route);
    act(() => root?.unmount());
    container?.remove();
    const only = {...model([service]), navigation: [{id: 'objects.example.service:job', label: 'Jobs', route: '/o/example.service:job', icon: 'cube', order: 1}]};
    await mount(only, '/settings');
    expect(container?.querySelector('main .settings-links')).not.toBeNull();
    expect(link()).toBeNull();
    act(() => root?.unmount());
    container?.remove();
    // Its address, opened all the same, says there is nothing to choose.
    await mount(only, route);
    expect(radios()).toHaveLength(0);
    expect(text(container?.querySelector('main'))).toContain('There is one app you can use here');
  });

  it('lists the apps the member can use, marks the default, and keeps a choice', async () => {
    window.localStorage.setItem(appPreferenceKey('device', scope), sales.id);
    const {rerender} = await mount(model([service, sales]), route);
    expect(container?.querySelector('main h1')?.textContent).toBe('Open the app in');
    const group = container?.querySelector('main fieldset');
    expect(group?.querySelector('legend')?.textContent).toBe('App to open first');
    expect(radios().map(radio => text(container?.querySelector(`label[for="${radio.id}"]`)))).toEqual(['Service Default', 'Sales', 'All features']);
    // The choice made for this device in the app menu is what opens, so it is what is checked.
    expect(named('Sales')?.checked).toBe(true);
    await choose('Service');
    expect(named('Service')?.checked).toBe(true);
    expect(text(container?.querySelector('main [role="status"]'))).toBe('Service will open first.');
    expect(window.localStorage.getItem(appPreferenceKey('default', scope))).toBe(service.id);
    expect(window.localStorage.getItem(appPreferenceKey('device', scope))).toBeNull();
    // What is on screen stays: the choice is for the next time.
    await rerender('/');
    expect(switcher()?.textContent).toContain('Sales');
    act(() => root?.unmount());
    container?.remove();
    await mount(model([service, sales]));
    expect(switcher()?.textContent).toContain('Service');
  });

  it('says so when the choice cannot be kept, and leaves the earlier one', async () => {
    await mount(model([sales, service]), route);
    const refuse = vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('refused'); });
    await choose('Service');
    const alert = container?.querySelector('main [role="alert"]');
    expect(text(alert)).toContain('Your choice was not kept');
    expect(text(alert)).toContain('Sales still opens first');
    expect(named('Sales')?.checked).toBe(true);
    refuse.mockRestore();
    await choose('Service');
    expect(container?.querySelector('main [role="alert"]')).toBeNull();
    expect(named('Service')?.checked).toBe(true);
  });

  it('says where the choice is kept: this browser, or this device in the app', async () => {
    const {rerender} = await mount(model([sales, service]), route);
    const note = () => text(container?.querySelector('main .appearance__note-line'));
    expect(note()).toBe('Your choice is kept in this browser only, for this workspace. It replaces a default you chose in the app menu.');
    device.inShell = true;
    await rerender(route);
    expect(note()).toBe('Your choice is kept on this device only, for this workspace. It replaces a default you chose in the app menu.');
  });

  it('names the browser tab and moves the focus to its heading when it opens from Settings', async () => {
    const {rerender} = await mount(model([sales, service]), '/settings');
    await rerender(route);
    expect(document.title).toContain('Open the app in');
    expect(document.activeElement?.textContent).toBe('Open the app in');
    expect(document.activeElement?.tagName).toBe('H1');
  });

  it('never offers or checks an app the member can no longer use', async () => {
    window.localStorage.setItem(appPreferenceKey('default', scope), 'example.gone:gone');
    await mount(model([sales, service]), route);
    expect(radios()).toHaveLength(3);
    expect(named('Sales')?.checked).toBe(true);
  });
});
