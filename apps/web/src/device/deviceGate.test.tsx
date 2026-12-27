// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMenuExit, DeviceMenuSection} from './DeviceMenu';
import {DeviceGate, FEATURES_CHANGED_EVENT, LOCALS_RECHECK_MS} from './DeviceGate';
import type {DeviceSessionClient, DeviceStatus, LocalPluginList, LocalWorkspaceList} from './session';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};
const notebook = {id: 'l1', name: 'Notebook', ownerName: 'Ada', createdAt: '2026-12-01T09:00:00Z', openedAt: null};

const carried = [
  {id: 'platform.sales', name: 'Sales', description: 'Leads and opportunities.', enabled: false},
  {id: 'platform.contacts', name: 'Contacts', description: 'People and organisations.', enabled: false},
  {id: 'platform.activities', name: 'Activities', description: 'Tasks, events and a timeline.', enabled: false},
];

function client(lists: LocalWorkspaceList[]): DeviceSessionClient & {reads: () => number} {
  let reads = 0;
  const status = async () => signedOut;
  return {
    reads: () => reads,
    status,
    signIn: status, openDemo: status, signOut: status, createLocal: status, openLocal: status, deleteLocal: status,
    localWorkspaces: async () => lists[Math.min(reads++, lists.length - 1)]!,
    localPlugins: async () => ({plugins: carried.map(plugin => ({...plugin})), open: false}),
    setLocalPlugins: async () => ({plugins: [], open: true}),
    exportBackup: async () => ({outcome: 'shared', detail: null, recoveryKey: null}),
    exportReadable: async () => ({outcome: 'shared', detail: null, recoveryKey: null}),
    newRecoveryKey: async () => 'ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789',
    restoreBackup: async () => null,
    forgetPickedBackup: async () => undefined,
    chooseBackupFolder: async () => ({outcome: 'cancelled', autoBackup: {on: false, folderName: null, lastBackupAt: null, failure: null}}),
    stopBackups: async () => ({on: false, folderName: null, lastBackupAt: null, failure: null}),
    shareBackupKey: async () => true,
    unshareBackupKey: async () => false,
  };
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.useFakeTimers();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

function setVisibility(state: 'visible' | 'hidden') {
  Object.defineProperty(document, 'visibilityState', {configurable: true, get: () => state});
  document.dispatchEvent(new Event('visibilitychange'));
}

describe('the sign-in screen after the phone unlocks (review P2)', () => {
  it('reads the local workspaces again, so recovered protection and a new passcode show', async () => {
    const locked: LocalWorkspaceList = {workspaces: [notebook], canDelete: false, canExport: false, unavailable: 'this phone could not protect them; try again after unlocking it'};
    const unlocked: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null};
    // The shell recovers only after its unlock check: the first read on
    // returning still sees the old state, the later one the new.
    const fake = client([locked, locked, unlocked]);
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(container.textContent).toContain('Local workspaces are unavailable on this device');

    await act(async () => setVisibility('hidden'));
    expect(fake.reads()).toBe(1);
    await act(async () => { setVisibility('visible'); await vi.advanceTimersByTimeAsync(0); });
    expect(fake.reads()).toBe(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(LOCALS_RECHECK_MS); });
    expect(fake.reads()).toBe(3);
    expect(container.textContent).not.toContain('Local workspaces are unavailable on this device');
    expect(container.querySelector('[aria-label="Delete Notebook"]')).not.toBeNull();
  });
});

describe('the device settings for local workspaces', () => {
  it('starts the create form with the name from settings', async () => {
    const fake = client([{workspaces: [], canDelete: true, canExport: false, unavailable: null}]);
    fake.status = async () => ({...signedOut, defaultOwnerName: 'Ada Lovelace'});
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const start = [...container.querySelectorAll('button')].find(button => button.textContent?.includes('Create a local workspace'));
    expect(start).toBeDefined();
    await act(async () => start?.dispatchEvent(new MouseEvent('click', {bubbles: true})));
    const owner = container.querySelector<HTMLInputElement>('#device-local-owner');
    expect(owner?.value).toBe('Ada Lovelace');
  });

  it('reminds there is no backup each time a local workspace opens, until dismissed', async () => {
    let phase: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
    const fake = client([{workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}]);
    fake.status = async () => phase;
    fake.signOut = async () => { phase = signedOut; return phase; };
    fake.openLocal = async () => { phase = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'}; return phase; };
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const reminder = 'The app knows of no backup of this workspace';
    expect(container.textContent).toContain(reminder);
    const button = (label: string) => [...container.querySelectorAll('button')].find(item => item.textContent === label);
    await act(async () => button('OK')?.dispatchEvent(new MouseEvent('click', {bubbles: true})));
    expect(container.textContent).not.toContain(reminder);

    await act(async () => { button('Close workspace')?.dispatchEvent(new MouseEvent('click', {bubbles: true})); await vi.advanceTimersByTimeAsync(0); });
    await act(async () => { button('Open')?.dispatchEvent(new MouseEvent('click', {bubbles: true})); await vi.advanceTimersByTimeAsync(0); });
    expect(container.textContent).toContain(reminder);
  });
});

describe('the reminder about backups', () => {
  const words = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
  const press = async (label: string) => {
    await act(async () => {
      [...container.querySelectorAll('button')].find(item => item.textContent === label)?.dispatchEvent(new MouseEvent('click', {bubbles: true}));
      await vi.advanceTimersByTimeAsync(0);
    });
  };
  const open: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
  const listed = (lastBackupAt: string | null): LocalWorkspaceList => ({workspaces: [{...notebook, lastBackupAt}], canDelete: true, canExport: true, unavailable: null});
  const show = async (fake: DeviceSessionClient) => {
    fake.status = async () => open;
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  };

  it('goes once a backup is made by hand', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    await show(client([listed(null), listed('2026-12-25T12:00:00Z')]));
    expect(words()).toContain('The app knows of no backup of this workspace');
    await press('Backups');
    await press('Export a backup');
    expect(words()).toContain('The backup was saved.');
    expect(words()).not.toContain('The app knows of no backup of this workspace');
    expect(words()).not.toContain('The last backup of this workspace');
  });

  it('comes back with the date once that backup is a week old', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    await show(client([listed('2026-12-19T12:00:00Z')]));
    expect(words()).not.toContain('The last backup of this workspace');
    act(() => root.unmount());
    root = createRoot(container);
    await show(client([listed('2026-12-17T12:00:00Z')]));
    expect(words()).toContain('The last backup of this workspace is from');
  });

  it('is due at once after a new recovery key, though it was hidden before', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    const recent = listed('2026-12-24T12:00:00Z');
    const earlier: LocalWorkspaceList = {...recent, workspaces: recent.workspaces.map(item => ({...item, lastBackupEarlierKey: true}))};
    await show(client([recent, earlier]));
    expect(words()).not.toContain('last backup of this workspace');
    await press('Backups');
    await press('Make a new recovery key…');
    await press('Make a new key');
    await press('I have kept it');
    expect(words()).toContain('Your current recovery key does not open the last backup of this workspace');
  });

  it('comes back for an earlier key after the one about its age was hidden', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    const old = listed('2026-12-01T12:00:00Z');
    const earlier: LocalWorkspaceList = {...old, workspaces: old.workspaces.map(item => ({...item, lastBackupEarlierKey: true}))};
    await show(client([old, earlier]));
    expect(words()).toContain('The last backup of this workspace is from');
    await press('OK');
    expect(words()).not.toContain('last backup of this workspace');
    await press('Backups');
    await press('Make a new recovery key…');
    await press('Make a new key');
    expect(words()).toContain('Your current recovery key does not open the last backup of this workspace');
  });

  it('is read again before a delete is asked, as an automatic backup under the new key may have been made', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    const recent = listed('2026-12-24T12:00:00Z');
    const earlier: LocalWorkspaceList = {...recent, workspaces: recent.workspaces.map(item => ({...item, lastBackupEarlierKey: true}))};
    await show(client([earlier, recent]));
    await press('Delete this workspace…');
    expect(words()).toContain('its recovery key');
    expect(words()).not.toContain('not your current one');
  });

  it('is not held back by a date still to come', async () => {
    vi.setSystemTime(new Date('2026-12-25T12:00:00Z'));
    await show(client([listed('2031-01-01T12:00:00Z')]));
    expect(words()).toContain('The app knows of no backup of this workspace');
    expect(words()).not.toContain('2031');
  });

  it('claims nothing while the device has not said', async () => {
    const fake = client([]);
    fake.localWorkspaces = async () => { throw new Error('locked'); };
    await show(fake);
    expect(words()).not.toContain('no backup');
  });
});

describe('the features of a local workspace', () => {
  const click = (element: Element | null | undefined) => element?.dispatchEvent(new MouseEvent('click', {bubbles: true}));
  const button = (label: string) => [...container.querySelectorAll('button')].find(item => item.textContent === label);

  it('starts a new workspace with every plugin, less the ones unticked', async () => {
    const fake = client([{workspaces: [], canDelete: true, canExport: false, unavailable: null}]);
    const created: unknown[][] = [];
    fake.createLocal = async (...args) => { created.push(args); return signedOut; };
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    await act(async () => { click(button('Create a local workspace')); await vi.advanceTimersByTimeAsync(0); });

    const boxes = [...container.querySelectorAll<HTMLInputElement>('input[name="device-local-plugin"]')];
    expect(boxes.map(box => box.labels?.[0]?.textContent)).toEqual(['Sales', 'Contacts', 'Activities']);
    expect(boxes.every(box => box.checked)).toBe(true);
    await act(async () => click(boxes[0]));
    expect(boxes[0]?.checked).toBe(false);

    const name = container.querySelector<HTMLInputElement>('#device-local-name')!;
    const owner = container.querySelector<HTMLInputElement>('#device-local-owner')!;
    const type = (input: HTMLInputElement, value: string) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value);
      input.dispatchEvent(new Event('input', {bubbles: true}));
    };
    await act(async () => { type(name, 'Tuga'); type(owner, 'Ada'); });
    await act(async () => { click(button('Create and open')); await vi.advanceTimersByTimeAsync(0); });
    expect(created).toEqual([['Tuga', 'Ada', ['platform.contacts', 'platform.activities']]]);
  });

  it('turns a feature on in the open workspace and tells the shell to read its navigation again', async () => {
    const open: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Tuga', member: 'Ada', localId: 'l1', remindNoBackup: false};
    const fake = client([{workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}]);
    fake.status = async () => open;
    let state: LocalPluginList = {plugins: carried.map(plugin => ({...plugin, enabled: plugin.id !== 'platform.sales'})), open: true};
    fake.localPlugins = async () => state;
    const changes: Record<string, boolean>[] = [];
    fake.setLocalPlugins = async enabled => {
      changes.push(enabled);
      state = {...state, plugins: state.plugins.map(plugin => plugin.id in enabled ? {...plugin, enabled: enabled[plugin.id]!} : plugin)};
      return state;
    };
    const changed = vi.fn();
    window.addEventListener(FEATURES_CHANGED_EVENT, changed);
    try {
      await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
      await act(async () => { await vi.advanceTimersByTimeAsync(0); });
      await act(async () => { click(button('Features')); await vi.advanceTimersByTimeAsync(0); });
      const sales = () => [...container.querySelectorAll<HTMLInputElement>('input[name="device-feature"]')].find(box => box.value === 'platform.sales');
      expect(sales()?.checked).toBe(false);
      await act(async () => { click(sales()); await vi.advanceTimersByTimeAsync(0); });
      expect(changes).toEqual([{'platform.sales': true}]);
      expect(sales()?.checked).toBe(true);
      expect(changed).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener(FEATURES_CHANGED_EVENT, changed);
    }
  });
});
