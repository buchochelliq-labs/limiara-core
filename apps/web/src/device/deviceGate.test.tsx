// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceGate, LOCALS_RECHECK_MS} from './DeviceGate';
import type {DeviceSessionClient, DeviceStatus, LocalWorkspaceList} from './session';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null};
const notebook = {id: 'l1', name: 'Notebook', ownerName: 'Ada', createdAt: '2026-12-01T09:00:00Z', openedAt: null};

function client(lists: LocalWorkspaceList[]): DeviceSessionClient & {reads: () => number} {
  let reads = 0;
  const status = async () => signedOut;
  return {
    reads: () => reads,
    status,
    signIn: status, openDemo: status, signOut: status, createLocal: status, openLocal: status, deleteLocal: status,
    localWorkspaces: async () => lists[Math.min(reads++, lists.length - 1)]!,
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
    const locked: LocalWorkspaceList = {workspaces: [notebook], canDelete: false, unavailable: 'this phone could not protect them; try again after unlocking it'};
    const unlocked: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, unavailable: null};
    // The shell recovers only after its unlock check: the first read on
    // returning still sees the old state, the later one the new.
    const fake = client([locked, locked, unlocked]);
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p></DeviceGate>));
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
    const fake = client([{workspaces: [], canDelete: true, unavailable: null}]);
    fake.status = async () => ({...signedOut, defaultOwnerName: 'Ada Lovelace'});
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const start = [...container.querySelectorAll('button')].find(button => button.textContent?.includes('Create a local workspace'));
    expect(start).toBeDefined();
    await act(async () => start?.dispatchEvent(new MouseEvent('click', {bubbles: true})));
    const owner = container.querySelector<HTMLInputElement>('#device-local-owner');
    expect(owner?.value).toBe('Ada Lovelace');
  });

  it('reminds there is no backup each time a local workspace opens, until dismissed', async () => {
    let phase: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
    const fake = client([{workspaces: [notebook], canDelete: true, unavailable: null}]);
    fake.status = async () => phase;
    fake.signOut = async () => { phase = signedOut; return phase; };
    fake.openLocal = async () => { phase = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'}; return phase; };
    await act(async () => root.render(<DeviceGate client={fake}><p>workspace</p></DeviceGate>));
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    const reminder = 'There is no backup of this workspace';
    expect(container.textContent).toContain(reminder);
    const button = (label: string) => [...container.querySelectorAll('button')].find(item => item.textContent === label);
    await act(async () => button('OK')?.dispatchEvent(new MouseEvent('click', {bubbles: true})));
    expect(container.textContent).not.toContain(reminder);

    await act(async () => { button('Close')?.dispatchEvent(new MouseEvent('click', {bubbles: true})); await vi.advanceTimersByTimeAsync(0); });
    await act(async () => { button('Open')?.dispatchEvent(new MouseEvent('click', {bubbles: true})); await vi.advanceTimersByTimeAsync(0); });
    expect(container.textContent).toContain(reminder);
  });
});
