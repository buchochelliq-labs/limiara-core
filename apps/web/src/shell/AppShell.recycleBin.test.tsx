// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient} from '../objects/api';
import type {BinRow} from '../objects/bin';
import {AppShell} from './AppShell';
import {shellFixture} from './data';
import type {ShellViewModel} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); window.localStorage.clear(); vi.unstubAllGlobals(); vi.useRealTimers(); });

const base = shellFixture('ready');
const things = {id: 'custom:thing', label: 'Things', route: '/o/custom:thing', icon: 'cube', order: 1};
const row = (id: string, by: string): BinRow => ({id, object: 'custom:thing', label: 'Thing', name: `Thing ${id}`, version: 1, deletedAt: '2026-12-20T09:00:00Z', deletedBy: {id: by, name: 'Someone'}, keptUntil: null, keptReason: 'no_removal_date', canRestore: true, linked: 0, belongsTo: null});
function client(rows: BinRow[]) {
  return {...createFixtureObjectsClient(), listBin: vi.fn(async () => ({rows, nextCursor: null})), binTypes: vi.fn(async () => []), undeleteRecord: vi.fn(async () => ({lookupsRestored: null}) as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>)};
}
const settle = () => act(async () => { for (let turn = 0; turn < 5; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
async function show(model: ShellViewModel, objectsClient: ObjectsClient, {route = '/recycle-bin', onSignOut}: {route?: string; onSignOut?: () => void} = {}) {
  await act(async () => { root.render(<AppShell model={model} route={route} onNavigate={() => undefined} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={objectsClient} onSignOut={onSignOut} />); });
  await settle();
}
const text = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? item.textContent ?? '').trim() === name);
const press = async (name: string) => { const found = button(name); if (!found) throw new Error(`no button ${name}`); await act(async () => { found.click(); }); await settle(); };
const inMode = (mode: string | undefined, navigation = [things]): ShellViewModel => ({...base, navigation, apps: [], workspaces: base.workspaces.map(item => ({...item, mode})) as ShellViewModel['workspaces']});

describe('the recycle bin in the shell (ADR 0056)', () => {
  it('tells the page who the member is and how the workspace is kept', async () => {
    const mine = client([row('1', base.user.id), row('2', 'another')]);
    await show(inMode('replica'), mine);
    expect(text()).toContain('This is what this device holds');
    expect([...container.querySelectorAll('.bin-table tbody tr')].map(item => item.children[2]?.textContent)).toEqual(['Me', 'Someone']);
    expect(text()).toContain('removed for good after 15 days');
    await show(inMode('local'), mine);
    expect(text()).not.toContain('This is what this device holds');
    expect(text()).toContain('Each record shows the day it is kept until');
    await show(inMode(undefined), mine);
    expect(text()).toContain('removed for good after 15 days');
    expect(text()).not.toContain('are not listed here');
  });

  it('offers to delete for good and to empty only to those who may modify every record, and never on a synced phone', async () => {
    const offered = async (mode: string | undefined, permissions: string[]) => {
      await show({...inMode(mode), permissions}, client([row('1', 'x')]));
      const empty = button('Empty bin') !== undefined;
      await press('Select');
      const remove = button('Delete for good') !== undefined;
      act(() => root.unmount());
      root = createRoot(container);
      return [empty, remove];
    };
    expect(await offered(undefined, ['records.modify_all'])).toEqual([true, true]);
    expect(await offered('local', ['records.modify_all'])).toEqual([true, true]);
    expect(await offered('replica', ['records.modify_all'])).toEqual([false, false]);
    expect(await offered(undefined, ['records.view_all'])).toEqual([false, false]);
  });

  it('names the features whose deleted records are on their own pages', async () => {
    await show(inMode(undefined, [things, {id: 'contacts', label: 'People', route: '/contacts', icon: 'people', order: 2}]), client([]));
    expect(text()).toContain('Deleted records of People are not listed here');
  });

  it('starts afresh in another workspace, and stops what was being restored in the last', async () => {
    const first = client([row('1', 'x'), row('2', 'x')]);
    let answer: () => void = () => undefined;
    first.undeleteRecord.mockImplementation(() => new Promise(resolve => { answer = () => resolve({lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>); }));
    await show(inMode(undefined), first);
    const search = () => container.querySelector<HTMLInputElement>('.bin-filters input')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(search(), 'thing');
      search().dispatchEvent(new Event('input', {bubbles: true}));
    });
    await press('Select');
    await press('Select all shown');
    await press('Restore 2');
    const second = client([row('9', 'x')]);
    await show({...inMode(undefined), activeWorkspaceId: 'w-other', workspaces: [{...base.workspaces[0]!, id: 'w-other'}]}, second);
    expect(second.listBin.mock.calls).toEqual([[expect.not.objectContaining({search: 'thing'}), expect.anything()]]);
    expect(search().value).toBe('');
    expect(button('Restore Thing 9')).toBeDefined();
    expect(button('Stop')).toBeUndefined();
    await act(async () => { answer(); });
    await settle();
    expect(first.undeleteRecord).toHaveBeenCalledTimes(1);
  });

  it('stops what is being restored when the member signs out, not when they open another page', async () => {
    for (const leaves of ['page', 'session']) {
      const objects = client([row('1', 'x'), row('2', 'x')]);
      const answers: (() => void)[] = [];
      objects.undeleteRecord.mockImplementation(() => new Promise(resolve => { answers.push(() => resolve({lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>)); }));
      const onSignOut = vi.fn();
      await show(inMode(undefined), objects, {onSignOut});
      await press('Select');
      await press('Select all shown');
      await press('Restore 2');
      if (leaves === 'page') await show(inMode(undefined), objects, {route: '/settings', onSignOut});
      else {
        const menu = container.querySelector<HTMLButtonElement>('.user-menu button, button[aria-haspopup][class*="user"]');
        if (!menu) throw new Error('no user menu');
        await act(async () => { menu.click(); });
        await act(async () => { [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === 'Sign out')?.click(); });
        expect(onSignOut).toHaveBeenCalled();
      }
      await act(async () => { answers[0]?.(); });
      await settle();
      expect(objects.undeleteRecord).toHaveBeenCalledTimes(leaves === 'page' ? 2 : 1);
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('is offered to a member who can read an object that no menu shows', async () => {
    const link = () => container.querySelector('.shell-nav a[href="/recycle-bin"]');
    // What the app makes of a workspace whose features add nothing to the menus.
    const none: ShellViewModel = {...inMode(undefined, []), status: 'empty', apps: [], message: 'no-features'};
    const summaries = (await createFixtureObjectsClient().listObjects()).objects;
    const reads = (read: boolean) => ({...client([]), listObjects: vi.fn(async () => ({objects: summaries.map(object => ({...object, access: {...object.access, read}})), canManage: false}))});
    await show(none, reads(false), {route: '/settings'});
    expect(link()).toBeNull();
    act(() => root.unmount());
    root = createRoot(container);
    await show(none, reads(true), {route: '/settings'});
    expect(link()).not.toBeNull();
    act(() => root.unmount());
    root = createRoot(container);
    // Nothing is asked where a menu already shows one.
    const shown = reads(true);
    await show(inMode(undefined), shown, {route: '/settings'});
    expect(link()).not.toBeNull();
    expect(shown.listObjects).not.toHaveBeenCalled();
  });

  it('asks nothing without a workspace, and asks again after a failure', async () => {
    const link = () => container.querySelector('.shell-nav a[href="/recycle-bin"]');
    const none: ShellViewModel = {...inMode(undefined, []), status: 'empty', apps: [], message: 'no-features'};
    const objects = (await createFixtureObjectsClient().listObjects()).objects.map(object => ({...object, access: {...object.access, read: true}}));
    const listObjects = vi.fn(async () => ({objects, canManage: false}));
    const asked = {...client([]), listObjects};
    await show({...none, workspaces: [], activeWorkspaceId: '', message: 'no-workspaces'}, asked, {route: '/settings'});
    expect(listObjects).not.toHaveBeenCalled();
    listObjects.mockRejectedValueOnce(new ObjectsApiError('unavailable'));
    await show(none, asked, {route: '/settings'});
    expect(link()).toBeNull();
    // Back in front, as the features are read again.
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    await settle();
    expect(link()).not.toBeNull();
    expect(listObjects).toHaveBeenCalledTimes(2);
    await act(async () => { window.dispatchEvent(new Event('focus')); });
    expect(listObjects).toHaveBeenCalledTimes(2);
  });

  it('asks again by itself after a while, unless it was refused', async () => {
    const none: ShellViewModel = {...inMode(undefined, []), status: 'empty', apps: [], message: 'no-features'};
    for (const [reason, times] of [
      [new ObjectsApiError('unavailable'), 2], [new ObjectsApiError('unavailable', 'platform.unavailable'), 2],
      [new ObjectsApiError('unavailable', 'auth.unauthenticated'), 1], [new ObjectsApiError('denied'), 1],
    ] as const) {
      vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
      const listObjects = vi.fn(async () => { throw reason; });
      await act(async () => { root.render(<AppShell model={none} route="/settings" onNavigate={() => undefined} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={{...client([]), listObjects}} />); });
      await act(async () => { await vi.advanceTimersByTimeAsync(16_000); });
      expect(listObjects).toHaveBeenCalledTimes(times);
      vi.useRealTimers();
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('keeps an outcome through a change of features, and drops it once seen and left', async () => {
    const objects = client([row('1', 'x')]);
    objects.undeleteRecord.mockRejectedValue(new ObjectsApiError('denied'));
    await show(inMode(undefined), objects);
    await press('Restore Thing 1');
    const why = 'You do not have permission to restore Thing 1.';
    expect(text()).toContain(why);
    const changed = {...inMode(undefined), activationRevision: 'another'};
    await show(changed, objects);
    expect(text()).toContain(why);
    await show(changed, objects, {route: '/settings'});
    await show(changed, objects);
    expect(button('Restore Thing 1')).toBeDefined();
    expect(text()).not.toContain(why);
  });

  it('stops when another member signed in in another tab', async () => {
    for (const id of [base.user.id, 'another']) {
      const asked = vi.fn(async () => new Response(JSON.stringify({user: {id, display_name: 'X'}})));
      vi.stubGlobal('fetch', asked);
      const objects = client([row('1', 'x'), row('2', 'x')]);
      await show(inMode(undefined), objects);
      asked.mockClear();
      await press('Select');
      await press('Select all shown');
      let answer: () => void = () => undefined;
      objects.undeleteRecord.mockImplementationOnce(() => new Promise(resolve => { answer = () => resolve({lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>); }));
      await press('Restore 2');
      // Nobody can have signed in elsewhere while this page kept the focus.
      expect(asked).not.toHaveBeenCalled();
      await act(async () => { window.dispatchEvent(new Event('blur')); });
      await act(async () => { answer(); });
      await settle();
      expect(asked).toHaveBeenCalledWith('/api/v1/me', expect.anything());
      expect(objects.undeleteRecord).toHaveBeenCalledTimes(id === 'another' ? 1 : 2);
      if (id === 'another') expect(text()).toContain('Someone else is signed in now, so 1 record was not restored. Load the page again.');
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('deletes nothing for good while nobody can say who is signed in, where a restore goes on', async () => {
    const asked = vi.fn(async () => { throw new TypeError('offline'); });
    const objects = {
      ...client([row('1', 'x')]),
      previewBinDeletion: vi.fn(async (records: readonly {id: string}[]) => ({fates: records.map(({id}) => ({id, linked: 0, code: null})), linked: 0})),
      deleteFromBin: vi.fn(async (records: readonly {id: string}[]) => ({fates: records.map(({id}) => ({id, linked: 0, code: null})), deleted: records.length})),
    };
    await show({...inMode(undefined), permissions: ['records.modify_all']}, objects);
    await press('Select');
    await press('Select all shown');
    const now = vi.spyOn(performance, 'now');
    await press('Delete for good');
    now.mockReturnValue(performance.now() + 60_000);
    vi.stubGlobal('fetch', asked);
    await act(async () => { window.dispatchEvent(new Event('blur')); });
    await press('Delete 1 for good');
    expect(asked).toHaveBeenCalledTimes(1);
    expect(objects.deleteFromBin).not.toHaveBeenCalled();
    expect(text()).toContain('Nothing was deleted. It could not be checked who is signed in, so 1 record was not deleted. Try again in a moment.');
    await press('Restore 1');
    expect(objects.undeleteRecord).toHaveBeenCalledTimes(1);
    now.mockRestore();
  });
});
