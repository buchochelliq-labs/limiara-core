// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceGate, LOCALS_RECHECK_MS} from './DeviceGate';
import type {DeviceSessionClient, DeviceStatus, LocalWorkspaceList} from './session';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, suggestedAddress: null, localId: null};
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
