// @vitest-environment happy-dom
import {act, type ReactNode} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceGate, DeviceSessionView, type DeviceViewProps} from '../device/DeviceGate';
import {energyReportsFromApi, type EnergyClient} from '../device/energy';
import type {DeviceMapClient} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {NavigationContext, type NavigationApp} from '../device/navigation';
import {DeviceSessionError, type AutoBackupStatus, type DeviceSessionClient, type DeviceStatus, type LocalWorkspaceList} from '../device/session';
import {createFixtureObjectsClient} from '../objects/api';
import {AppShell} from './AppShell';
import {shellFixture} from './data';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = 'ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789';
const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: false, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};
const localOpen: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
const ready: DeviceStatus = {...signedOut, phase: 'ready', server: 'https://limiara.example.com', workspace: 'Engines', member: 'Ada', lastSyncedAt: '2026-11-03T09:00:00Z', lease: {expiresAt: '2026-11-17T09:00:00Z', locked: false}};
const list: LocalWorkspaceList = {workspaces: [{id: 'l1', name: 'Notebook', ownerName: 'Ada', createdAt: '2026-12-01T09:00:00Z', openedAt: null}], canDelete: true, canExport: true, unavailable: null};
const off: AutoBackupStatus = {on: false, folderName: null, lastBackupAt: null, failure: null};
const now = Date.parse('2026-11-03T10:00:00Z');
const noop = () => undefined;

function energy(): EnergyClient {
  const sharing = {available: true, on: false, deletionPending: false, sentDays: 0, lastSentAt: null, problem: null};
  return {
    reports: vi.fn(async () => energyReportsFromApi({available: true, keep_days: 30, reports: []})),
    exportReports: vi.fn(async () => ({outcome: 'cancelled' as const, detail: null, reports: 0})),
    sharing: vi.fn(async () => sharing),
    setSharing: vi.fn(async () => sharing),
  };
}

function device(status: DeviceStatus): DeviceSessionClient {
  const answer = async () => status;
  return {
    status: answer, signIn: answer, openDemo: answer, signOut: answer, createLocal: answer, openLocal: answer, deleteLocal: answer,
    localWorkspaces: async () => list,
    localPlugins: async () => ({plugins: [{id: 'platform.sales', name: 'Sales', description: '', enabled: true}], open: true}),
    setLocalPlugins: async () => ({plugins: [], open: true}),
    // Like the shell: no backup until the workspace's recovery key has been made.
    exportBackup: async () => { throw new DeviceSessionError('local.recovery_key_first', 'make the recovery key first'); },
    exportReadable: async () => ({outcome: 'cancelled', detail: null, recoveryKey: null}),
    newRecoveryKey: async () => KEY,
    restoreBackup: async () => null,
    forgetPickedBackup: async () => undefined,
    chooseBackupFolder: async () => ({outcome: 'cancelled', autoBackup: off}),
    stopBackups: async () => off,
    shareBackupKey: async () => true,
    unshareBackupKey: async () => false,
  };
}

let container: HTMLDivElement;
let root: Root;
let narrow = true;
const widthListeners = new Set<() => void>();
beforeEach(() => {
  narrow = true;
  widthListeners.clear();
  // A phone's width: the shell offers its burger menu.
  vi.spyOn(window, 'matchMedia').mockImplementation(query => {
    const media = {
      get matches() { return narrow; }, media: query, onchange: null,
      addEventListener: (_type: string, listener: () => void) => { widthListeners.add(listener); },
      removeEventListener: (_type: string, listener: () => void) => { widthListeners.delete(listener); },
      addListener: noop, removeListener: noop, dispatchEvent: () => false,
    };
    return media as unknown as MediaQueryList;
  });
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const shell = (route = '/settings', onNavigate: (route: string) => void = noop) => <AppShell model={shellFixture('ready')} route={route} onNavigate={onNavigate} onWorkspaceChange={noop} onRetry={noop} objectsClient={createFixtureObjectsClient()} />;

async function render(element: ReactNode) {
  await act(async () => { root.render(element); });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
}

function view(status: DeviceStatus, extra: Partial<DeviceViewProps> = {}, children: ReactNode = shell()) {
  return <DeviceSessionView status={status} address="" now={now} onAddressChange={noop} onSignIn={noop} onDemo={noop} onCancel={noop}
    onAskSignOut={noop} onKeep={noop} onSignOut={noop} energy={energy()} {...extra}>{children}</DeviceSessionView>;
}

const drawer = () => container.querySelector<HTMLElement>('#mobile-navigation');
const buttonIn = (scope: ParentNode | null, name: string) => [...(scope?.querySelectorAll('button') ?? [])].find(item => item.textContent?.trim() === name);
async function click(element: Element | null | undefined) {
  if (!element) throw new Error(`nothing to click in ${container.innerHTML.slice(0, 400)}`);
  await act(async () => { element.dispatchEvent(new MouseEvent('click', {bubbles: true})); await new Promise(resolve => setTimeout(resolve, 0)); });
}
const openMenu = () => click(container.querySelector('.mobile-menu-button'));
async function widen() {
  narrow = false;
  await act(async () => { for (const listener of [...widthListeners]) listener(); });
}

describe('Settings, Navigation app', () => {
  const link = () => container.querySelector('a[href="/settings/navigation"]');
  const settings = (apps: NavigationApp[], allowed: boolean | null) => <NavigationContext.Provider value={{apps: async () => apps, open: async () => true}}>
    <DeviceMapContext.Provider value={{ways: async () => (allowed === null ? null : {allowed, company: 'Mapmakers'})} as unknown as DeviceMapClient}>{shell()}</DeviceMapContext.Provider></NavigationContext.Provider>;
  it.each([
    [[{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}], null, true], [[{id: 'apple', name: 'Apple Maps'}], null, false], [[{id: 'apple', name: 'Apple Maps'}], false, false],
    // Only one app, but a yes that the member may want to take back.
    [[{id: 'apple', name: 'Apple Maps'}], true, true],
  ] as [NavigationApp[], boolean | null, boolean][])('with %j and a yes of %s, listed: %s', async (apps, allowed, listed) => {
    await render(settings(apps, allowed));
    expect(link() !== null).toBe(listed);
  });
});

describe('the open workspace’s controls in the app’s menu', () => {
  it('leaves nothing above the workspace when nothing needs attention, and puts the controls in the menu', async () => {
    await render(<DeviceGate client={device(localOpen)} energy={energy()}>{shell()}</DeviceGate>);
    expect(container.querySelector('.device-notices')).toBeNull();
    expect(container.querySelector('.device-bar')).toBeNull();
    expect(buttonIn(container, 'Features')).toBeUndefined();
    expect(container.querySelector('.mobile-menu-button')?.getAttribute('aria-describedby')).toBeNull();

    await openMenu();
    const menu = drawer();
    const section = menu?.querySelector('section.device-menu');
    expect(section?.querySelector('h2')?.textContent).toBe('Workspace');
    expect(section?.textContent).toContain('Notebook · local workspace, only on this device');
    for (const name of ['Features', 'Backups', 'Delete this workspace…']) expect(buttonIn(section ?? null, name), name).toBeDefined();
    expect(buttonIn(section ?? null, 'Battery use')).toBeUndefined();
    expect(container.textContent).not.toContain('This device');
    // Closing the workspace is the menu's very last control.
    const buttons = [...(menu?.querySelectorAll('button') ?? [])];
    expect(buttons.at(-1)?.textContent).toBe('Close workspace');
  });

  it('opens Features inside the menu, which stays open', async () => {
    await render(<DeviceGate client={device(localOpen)} energy={energy()}>{shell()}</DeviceGate>);
    await openMenu();
    const features = buttonIn(drawer(), 'Features');
    await click(features);
    expect(drawer()?.querySelector('#device-features-title')).not.toBeNull();
    expect(buttonIn(drawer(), 'Features')?.getAttribute('aria-expanded')).toBe('true');
    expect(container.querySelector('.device-app > .device-notices #device-features-title')).toBeNull();
  });

  it('keeps the menu open while a recovery key is on screen', async () => {
    await render(<DeviceGate client={device(localOpen)} energy={energy()}>{shell()}</DeviceGate>);
    await openMenu();
    await click(buttonIn(drawer(), 'Backups'));
    await click(buttonIn(drawer(), 'Export a backup'));
    await click(buttonIn(drawer(), 'Make the recovery key'));
    expect(drawer()?.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);

    await act(async () => { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    expect(drawer()).not.toBeNull();
    expect(container.querySelector<HTMLButtonElement>('.mobile-drawer-backdrop')?.disabled).toBe(true);
    expect(drawer()?.querySelector<HTMLButtonElement>('.mobile-drawer__header button[aria-label="Close navigation"]')?.disabled).toBe(true);
    expect(buttonIn(drawer(), 'Close workspace')?.disabled).toBe(true);
    await click(drawer()?.querySelector('a[href="/"]'));
    expect(drawer()).not.toBeNull();

    await click(buttonIn(drawer(), 'I have kept it'));
    await act(async () => { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    expect(drawer()).toBeNull();
  });

  it('keeps a held-open menu on screen when the screen widens past the phone layout', async () => {
    await render(<DeviceGate client={device(localOpen)} energy={energy()}>{shell()}</DeviceGate>);
    await openMenu();
    const layer = () => container.querySelector('.mobile-drawer-layer');
    expect(layer()?.classList.contains('mobile-drawer-layer--held')).toBe(false);
    await click(buttonIn(drawer(), 'Backups'));
    await click(buttonIn(drawer(), 'Export a backup'));
    await click(buttonIn(drawer(), 'Make the recovery key'));

    // Turned to landscape: the wide layout hides the phone menu, but
    // app-shell.css shows a held one (.mobile-drawer-layer--held) at any width.
    await widen();
    expect(drawer()?.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);
    expect(layer()?.classList.contains('mobile-drawer-layer--held')).toBe(true);

    // Once the key is kept, the wide layout takes the menu away.
    await click(buttonIn(drawer(), 'I have kept it'));
    expect(drawer()).toBeNull();
  });
});

describe('statuses above the open workspace', () => {
  const failed = (code: string): AutoBackupStatus => ({...off, folderName: 'Backups', failure: {at: '2026-12-07T10:00:00Z', code, stopped: true}});

  it('hides a notice until its status changes, keeps it in the menu, and marks the menu button', async () => {
    const gone = {...localOpen, autoBackup: failed('backup.folder_gone')};
    await render(view(gone, {locals: list, backupActions: device(localOpen)}));
    const notice = () => container.querySelector('.device-notices [role="alert"]');
    expect(notice()?.textContent).toContain('can no longer be reached');
    const burger = container.querySelector('.mobile-menu-button');
    const described = burger?.getAttribute('aria-describedby');
    expect(described && document.getElementById(described)?.textContent).toBe('The workspace needs attention');
    expect(burger?.querySelector('.attention-dot')).not.toBeNull();

    await click(container.querySelector('.device-notices button[aria-label="Hide this notice"]'));
    expect(container.querySelector('.device-notices')).toBeNull();
    await render(view(gone, {locals: list, backupActions: device(localOpen)}));
    expect(container.querySelector('.device-notices')).toBeNull();
    // Still reachable in the menu, and the menu button still says so.
    expect(container.querySelector('.mobile-menu-button')?.getAttribute('aria-describedby')).not.toBeNull();
    await openMenu();
    expect(drawer()?.querySelector('section.device-menu')?.textContent).toContain('can no longer be reached');

    // A different problem shows again.
    await render(view({...localOpen, autoBackup: failed('backup.no_backup_key')}, {locals: list, backupActions: device(localOpen)}));
    expect(notice()?.textContent).toContain('Make a new recovery key in Backups.');
  });

  it('never hides a locked lease, which blocks work', async () => {
    await render(view({...ready, lease: {expiresAt: '2026-11-02T09:00:00Z', locked: true}}));
    const locked = container.querySelector('.device-notices [role="alert"]');
    expect(locked?.textContent).toContain('This device has been offline too long');
    expect(container.querySelector('.device-notices button')).toBeNull();

    await render(view({...ready, lease: {expiresAt: '2026-11-04T09:00:00Z', locked: false}}));
    expect(container.querySelector('.device-notices [role="status"]')?.textContent).toContain('to keep working offline');
    await click(container.querySelector('.device-notices button[aria-label="Hide this notice"]'));
    expect(container.querySelector('.device-notices')).toBeNull();
  });

  it('puts signing out at the bottom of the menu for a synced workspace', async () => {
    await render(view(ready));
    expect(container.querySelector('.device-notices')).toBeNull();
    await openMenu();
    const buttons = [...(drawer()?.querySelectorAll('button') ?? [])];
    expect(buttons.at(-1)?.textContent).toBe('Sign out of this device');
    expect(drawer()?.querySelector('section.device-menu')?.textContent).toContain('Engines · synced');
  });
});

describe('Settings → Battery use', () => {
  it('is offered only in the device shell, and shows this phone’s reports', async () => {
    await render(shell('/settings'));
    expect(container.querySelector('a[href="/settings/battery"]')).toBeNull();

    const navigate = vi.fn();
    await render(view(ready, {}, shell('/settings', navigate)));
    const link = container.querySelector('main a[href="/settings/battery"]');
    expect(link?.textContent).toContain('Battery use');
    await click(link);
    expect(navigate).toHaveBeenCalledWith('/settings/battery');

    await render(view(ready, {}, shell('/settings/battery')));
    expect(container.querySelector('main h1')?.textContent).toBe('Battery use');
    expect(document.title).toContain('Battery use');
    const reports = container.querySelector('main .device-battery');
    expect(reports).not.toBeNull();
    // Under the page's own heading, with the share option for a synced workspace.
    expect(reports?.getAttribute('aria-labelledby')).toBe(container.querySelector('main h1')?.id);
    expect(reports?.querySelector('h2')).toBeNull();
    expect(container.querySelector('main')?.textContent).toContain('share them with this workspace');
  });
});
