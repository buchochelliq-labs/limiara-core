// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient} from './api';
import type {BinPage, BinQuery, BinRow} from './bin';
import type {BinFate, BinToEmpty} from './binRemoval';
import {RecycleBinPage} from './RecycleBin';
import {createStay, type Stay} from './stay';
import {FilesLocked} from '../shell/FilesLocked';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const row = (id: string, name: string, more: Partial<BinRow> = {}): BinRow => ({id, object: 'custom:job', label: 'Job', name, version: 2, deletedAt: `2026-12-24T10:30:0${id.length % 10}Z`, deletedBy: {id: 'u-me', name: 'Marta'}, keptUntil: '2027-01-08T12:00:00Z', keptReason: null, canRestore: true, linked: 0, belongsTo: null, ...more});
const leak = row('a1', 'Leak under the sink');
const cover = row('b1', 'Boiler cover, Café Central', {object: 'custom:plan', label: 'Plan', linked: 1});
const yearly = row('c1', 'Yearly boiler check');
const tied = row('d1', 'Tied', {canRestore: false, keptUntil: null, keptReason: 'feature_off'});
const all = [leak, cover, yearly];
const many = (count: number) => Array.from({length: count}, (_, index) => row(`r${index}`, `Record ${index}`));

let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  clock = 0;
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: true, media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as unknown as MediaQueryList);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); });
const again = () => { act(() => root.unmount()); root = createRoot(container); };

const lost = new ObjectsApiError('unavailable');
/** A workspace whose records go with as many others as `details` says; `codes` keeps one, with that reason. */
function workspace(rows: BinRow[] = all, {details = {b1: 3}, codes = {}}: {details?: Record<string, number>; codes?: Record<string, string>} = {}) {
  const state = {held: [...rows], details: {...details} as Record<string, number>, codes: {...codes} as Record<string, string>, unlisted: 0, staying: 0};
  const fate = (id: string): BinFate => {
    const code = !state.held.some(item => item.id === id) ? 'resource.unavailable' : state.codes[id];
    return code ? {id, linked: 0, code} : {id, linked: state.details[id] ?? 0, code: null};
  };
  const client = {
    ...createFixtureObjectsClient(),
    listBin: vi.fn(async ({search}: BinQuery): Promise<BinPage> => ({rows: state.held.filter(item => !search || item.name.toLowerCase().includes(search.toLowerCase())), nextCursor: null})),
    binTypes: vi.fn(async () => []),
    undeleteRecord: vi.fn(async (_: string, id: string) => { state.held = state.held.filter(item => item.id !== id); return {lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>; }),
    previewBinDeletion: vi.fn(async (records: readonly {id: string}[]) => { const fates = records.map(({id}) => fate(id)); return {fates, linked: fates.reduce((sum, item) => sum + item.linked, 0)}; }),
    deleteFromBin: vi.fn(async (records: readonly {id: string; linked: number}[]) => {
      const fates = records.map(({id, linked}): BinFate => { const found = fate(id); return found.linked > linked ? {id, linked: 0, code: 'recycle_bin.linked_changed'} : found; });
      const went = new Set(fates.filter(item => item.code === null).map(({id}) => id));
      state.held = state.held.filter(item => !went.has(item.id));
      return {fates, deleted: fates.reduce((sum, item) => sum + (item.code === null ? 1 + item.linked : 0), 0)};
    }),
    binToEmpty: vi.fn(async (): Promise<BinToEmpty> => ({cutoff: 'now', fingerprint: 'print', count: state.held.length + state.unlisted, linked: 0, unrestorable: state.unlisted, staying: state.staying})),
    emptyBin: vi.fn(async ({count}: {count: number}) => {
      if (count !== state.held.length + state.unlisted) throw new ObjectsApiError('conflict', 'recycle_bin.changed');
      const before = state.held.length + state.unlisted;
      state.held = state.held.slice(100);
      if (state.held.length === 0) state.unlisted = 0;
      const remaining = state.held.length + state.unlisted;
      return {deleted: before - remaining, featureOff: 0, remaining, nextCursor: remaining > 0 ? `after-${remaining}` : null};
    }),
  };
  return Object.assign(client, {state});
}

const settle = () => act(async () => { for (let turn = 0; turn < 6; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
type Options = {language?: string; type?: string; canRemove?: boolean; onDevice?: boolean; deviceOnly?: boolean; stay?: Stay; locked?: boolean};
/** The address, as the browser's Back would change it. */
let goTo: (type: string | undefined) => void;
function Page({client, type: first, locked = false, ...options}: Options & {client: ObjectsClient}) {
  const [type, setType] = useState(first);
  goTo = setType;
  return <FilesLocked locked={locked}><RecycleBinPage client={client} memberId="u-me" type={type} canRemove {...options} onNavigate={route => setType(new URL(route, 'http://x').searchParams.get('type') ?? undefined)} /></FilesLocked>;
}
async function show(client: ObjectsClient, {language = 'en-GB', ...options}: Options = {}) {
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><Page client={client} {...options} /></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (container.querySelector('h1')?.textContent !== (language === 'pt-PT' ? 'Reciclagem' : 'Recycle bin')) throw new Error('not yet'); });
}
const words = (element: Element | null | undefined = container) => (element?.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? words(item)).replace(/[\u2066-\u2069]/g, '') === name);
const press = async (name: string) => { const found = button(name); if (!found) throw new Error(`no button ${name} in ${[...container.querySelectorAll('button')].map(words).join(', ')}`); found.focus(); await act(async () => { found.click(); }); await settle(); };
const question = () => container.querySelector<HTMLDialogElement>('dialog.ui-question');
/** What the question says, a line for each paragraph and item. */
const says = () => [...question()?.querySelectorAll('h2, p, li, button') ?? []].map(words);
/** Reads it for long enough, then answers. */
const answer = async (name: string) => {
  clock += 1000;
  const found = [...question()?.querySelectorAll('button') ?? []].find(item => words(item) === name);
  if (!found) throw new Error(`no answer ${name} in ${says().join(' | ')}`);
  await act(async () => { found.click(); });
  await settle();
};
const notice = () => words(container.querySelector('.bin-page__notice'));
const boxes = () => [...container.querySelectorAll<HTMLInputElement>('.bin-rows input')];
const selected = () => [...container.querySelectorAll('[data-bin-row]')].filter(item => item.querySelector('input')?.checked).map(item => item.getAttribute('data-bin-row'));
async function askAll() { await press('Select'); await press('Select all shown'); await press('Delete for good'); }
function gate<Args extends unknown[], Value>(mock: {getMockImplementation(): ((...args: Args) => Promise<Value>) | undefined; mockImplementation(work: (...args: Args) => Promise<Value>): unknown}, at = 1) {
  const real = mock.getMockImplementation()!;
  let open: () => void = () => undefined;
  const waits = new Promise<void>(resolve => { open = resolve; });
  let call = 0;
  mock.mockImplementation(async (...args: Args) => { call += 1; if (call === at) await waits; return real(...args); });
  return {open: async () => { await act(async () => { open(); }); await settle(); }};
}
/** Chooses one, or a filter's value, as the browser does. */
const pick = async (name: string) => { await act(async () => { boxes().find(item => item.closest('[data-bin-row]')?.textContent?.includes(name))!.click(); }); };
const fill = async (field: string, value: string) => {
  const element = container.querySelector<HTMLInputElement | HTMLSelectElement>(field)!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(element) as object, 'value')!.set!.call(element, value);
    element.dispatchEvent(new Event(element instanceof HTMLSelectElement ? 'change' : 'input', {bubbles: true}));
  });
};
const undo = 'Their history goes too. This cannot be undone. If there is a backup from before, it still holds them.';

describe('who is offered it', () => {
  it('nobody without the permission, and nobody on a synced phone', async () => {
    for (const options of [{canRemove: false}, {onDevice: true}]) {
      await show(workspace([...all, tied]), options);
      expect(button('Empty bin')).toBeUndefined();
      await press('Select');
      expect(button('Delete for good')).toBeUndefined();
      expect(boxes()).toHaveLength(3);
      again();
    }
    await show(workspace(), {deviceOnly: true});
    expect(button('Empty bin')).toBeDefined();
  });

  it('chooses records that cannot be restored too, which Restore leaves alone', async () => {
    const client = workspace([leak, tied]);
    await show(client);
    await press('Select');
    await press('Select all shown');
    expect(words(container.querySelector('.page-header p'))).toBe('2 selected');
    await press('Restore 1');
    expect(client.undeleteRecord.mock.calls.map(([, id]) => id)).toEqual(['a1']);
  });

  it('offers Empty only for the whole bin, never while something is searched or filtered', async () => {
    const client = workspace();
    await show(client, {type: 'custom:job'});
    expect(button('Empty bin')).toBeUndefined();
    await press('Hide search and filters');
    expect(button('Empty bin')).toBeUndefined();
    await press('Search and filters (in use)');
    await press('Clear');
    await press('Hide search and filters');
    expect(button('Empty bin')).toBeDefined();
    await press('Select');
    expect(button('Empty bin')).toBeUndefined();
    client.state.held = [];
    again();
    await show(client);
    expect(button('Empty bin')).toBeUndefined();
  });
});

describe('the question', () => {
  it('names what goes, with the number of linked records the server says and not the row', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(1);
    expect(client.deleteFromBin).not.toHaveBeenCalled();
    expect(says()).toEqual(['Delete 6 records for good?', 'Leak under the sink', 'Boiler cover, Café Central, and 3 linked records', 'Yearly boiler check', undo, 'Delete 6 for good', 'Cancel']);
    expect(question()?.open).toBe(true);
    expect(question()?.getAttribute('role')).toBe('alertdialog');
    expect(words(document.getElementById(question()?.getAttribute('aria-labelledby') ?? ''))).toBe('Delete 6 records for good?');
    expect(words(document.getElementById(question()?.getAttribute('aria-describedby') ?? ''))).toContain('cannot be undone');
    expect(words(document.activeElement)).toBe('Cancel');
    await answer('Delete 6 for good');
    expect(client.deleteFromBin.mock.calls).toEqual([[[{object: 'custom:job', id: 'a1', version: 2, linked: 0}, {object: 'custom:plan', id: 'b1', version: 2, linked: 3}, {object: 'custom:job', id: 'c1', version: 2, linked: 0}]]]);
    expect(notice()).toBe('6 records were deleted for good.');
    expect(words()).toContain('The recycle bin is empty');
    expect(document.activeElement?.tagName).toBe('H1');
  });

  it('names five, and counts the rest and all that is linked', async () => {
    const client = workspace(many(8), {details: {r7: 2}});
    await show(client);
    await askAll();
    expect(says()).toEqual(['Delete 10 records for good?', ...many(5).map(item => item.name), 'and 3 more', 'In all, 2 linked records go with them.', undo, 'Delete 10 for good', 'Cancel']);
  });

  it('gives one number for linked records that two of them share, and none for one that was chosen', async () => {
    const client = workspace([leak, cover], {details: {a1: 2, b1: 2}});
    client.previewBinDeletion.mockImplementation(async records => ({fates: records.map(({id}) => ({id, linked: 2, code: null})), linked: 1}));
    await show(client);
    await askAll();
    expect(says().slice(0, 4)).toEqual(['Delete 3 records for good?', 'Leak under the sink', 'Boiler cover, Café Central', 'In all, 1 linked record goes with them.']);
  });

  it('asks about more than a hundred at once, promising no exact number it does not have', async () => {
    const client = workspace(many(150), {details: {r0: 1, r120: 1}});
    await show(client);
    await askAll();
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(2);
    expect(says()).toEqual(expect.arrayContaining(['Delete up to 152 records for good?', 'In all, up to 2 linked records go with them.', 'Delete up to 152 for good']));
    await answer('Delete up to 152 for good');
    expect(client.deleteFromBin.mock.calls.map(([records]) => records.length)).toEqual([100, 50]);
    expect(notice()).toBe('152 records were deleted for good.');
  });

  it('says what of it stays, and asks nothing when all of it does', async () => {
    const client = workspace([leak, tied, yearly], {codes: {d1: 'recycle_bin.feature_off', c1: 'records.version_conflict'}});
    await show(client);
    await askAll();
    expect(says()).toEqual(['Delete 1 record for good?', 'Leak under the sink', '1 record stays, because it is tied to a feature that is turned off.', '1 you selected cannot be deleted now, and stays.', 'Its history goes too. This cannot be undone. If there is a backup from before, it still holds it.', 'Delete 1 for good', 'Cancel']);
    await answer('Delete 1 for good');
    expect(notice()).toBe('Leak under the sink was deleted for good. 2 could not be deleted.');
    expect(selected()).toEqual(['d1', 'c1']);
    expect(words()).toContain('Tied was not deleted, because it is tied to a feature that is turned off. Turn that on first.');
    await press('Delete for good');
    expect(question()).toBeNull();
    expect(notice()).toBe('Nothing was deleted. 2 could not be deleted.');
    expect(client.deleteFromBin).toHaveBeenCalledTimes(1);
  });

  it('shows names as text only', async () => {
    await show(workspace([row('a', '<img src=x onerror=alert(1)>')]));
    await askAll();
    expect(question()?.querySelector('img')).toBeNull();
    expect(says()[1]).toBe('<img src=x onerror=alert(1)>');
  });

  it('says why nothing could be asked, and deletes nothing', async () => {
    for (const [reason, told] of [[lost, 'What would be deleted could not be counted, so nothing was deleted. Try again in a moment.'], [new ObjectsApiError('denied', 'auth.permission_denied'), 'You do not have permission to delete records for good.'], [new ObjectsApiError('unavailable', 'auth.unauthenticated'), 'You are signed out, so nothing was deleted. Sign in, then try again.']] as const) {
      const client = workspace();
      client.previewBinDeletion.mockRejectedValue(reason);
      client.binToEmpty.mockRejectedValue(reason);
      await show(client);
      await press('Empty bin');
      expect([question(), notice()]).toEqual([null, told]);
      await askAll();
      expect([question(), notice(), selected().length]).toEqual([null, told, 3]);
      again();
    }
  });
});

describe('the answer', () => {
  it('is no by Cancel, Escape, Back and a tap beside it, and gives the focus back', async () => {
    const client = workspace();
    await show(client);
    await press('Select');
    await press('Select all shown');
    const ways: Record<string, () => void> = {
      cancel: () => button('Cancel') && [...question()!.querySelectorAll('button')].at(-1)!.click(),
      escape: () => question()!.dispatchEvent(new Event('cancel', {cancelable: true})),
      back: () => window.dispatchEvent(new PopStateEvent('popstate')),
      beside: () => question()!.click(),
    };
    for (const [way, act_] of Object.entries(ways)) {
      await press('Delete for good');
      expect(question(), way).not.toBeNull();
      clock += 1000;
      await act(async () => { act_(); });
      await settle();
      expect(question(), way).toBeNull();
      expect(words(document.activeElement), way).toBe('Delete for good');
      expect(selected(), way).toHaveLength(3);
    }
    expect(client.deleteFromBin).not.toHaveBeenCalled();
  });

  it('has a place of its own for Back, and takes it away again', async () => {
    const push = vi.spyOn(window.history, 'pushState');
    const back = vi.spyOn(window.history, 'back').mockImplementation(() => undefined);
    await show(workspace());
    await askAll();
    expect(push).toHaveBeenCalledTimes(1);
    vi.spyOn(window.history, 'state', 'get').mockReturnValue({question: true});
    await answer('Cancel');
    expect(back).toHaveBeenCalledTimes(1);
  });

  it('counts no tap that comes with the one that asked', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    clock += 300;
    await press('Delete 6 for good');
    await act(async () => { [...question()!.querySelectorAll('button')].at(-1)!.click(); question()!.click(); });
    expect(question()).not.toBeNull();
    expect(client.deleteFromBin).not.toHaveBeenCalled();
    clock += 400;
    const yes = button('Delete 6 for good')!;
    await act(async () => { yes.click(); yes.click(); });
    await settle();
    expect(client.deleteFromBin).toHaveBeenCalledTimes(1);
  });

  it('takes the first of two answers: a yes after a no deletes nothing', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    clock += 1000;
    const [yes, no] = question()!.querySelectorAll('button');
    await act(async () => { no!.click(); yes!.click(); });
    await settle();
    expect(client.deleteFromBin).not.toHaveBeenCalled();
    expect([question(), selected().length]).toEqual([null, 3]);
  });

  it('asks once for two taps, and drops the question when the member turns away while it counts', async () => {
    const client = workspace();
    const door = gate(client.previewBinDeletion);
    await show(client);
    await press('Select');
    await press('Select all shown');
    await press('Delete for good');
    await press('Delete for good');
    await press('Restore 3');
    expect(words(container.querySelector('.sr-only[role="status"]'))).toBe('Counting what would be deleted…');
    await press('Cancel');
    await door.open();
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(1);
    expect(client.undeleteRecord).not.toHaveBeenCalled();
    expect(question()).toBeNull();
    expect(button('Select')?.getAttribute('aria-disabled')).toBeNull();
  });
});

describe('what a deletion says afterwards', () => {
  it('asks again with the new number when more would go, and deletes nothing more by itself', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    client.state.details.b1 = 5;
    await answer('Delete 6 for good');
    expect(client.deleteFromBin).toHaveBeenCalledTimes(1);
    expect(notice()).toBe('2 records were deleted for good. 1 could not be deleted.');
    expect(says()).toEqual(['Delete 6 records for good?', 'These were not deleted, because more would go with them than you were told. Check the new count.', 'Boiler cover, Café Central, and 5 linked records', undo, 'Delete 6 for good', 'Cancel']);
    expect(words(document.activeElement)).toBe('Cancel');
    await answer('Delete 6 for good');
    expect(client.deleteFromBin.mock.calls[1]?.[0]).toEqual([{object: 'custom:plan', id: 'b1', version: 2, linked: 5}]);
    expect(notice()).toBe('6 records were deleted for good.');
  });

  it('gives each reason its own words, and keeps selected what is still there', async () => {
    const codes = {a1: 'records.version_conflict', b1: 'recycle_bin.restored', c1: 'recycle_bin.feature_off', e1: 'resource.unavailable'};
    const client = workspace([...all, row('e1', 'Gone')]);
    await show(client);
    await askAll();
    client.deleteFromBin.mockImplementation(async records => { client.state.held = client.state.held.filter(({id}) => id !== 'b1' && id !== 'e1'); return {fates: records.map(({id}) => ({id, linked: 0 as const, code: codes[id as keyof typeof codes]})), deleted: 0}; });
    await answer('Delete 7 for good');
    expect(notice()).toBe('Nothing was deleted. 1 you selected is no longer in the recycle bin. 3 could not be deleted.');
    expect(words()).toContain('Leak under the sink was not deleted, because it changed meanwhile. Check it, then try again.');
    expect(words()).toContain('Boiler cover, Café Central was not deleted, because it was restored meanwhile.');
    expect(words()).toContain('Yearly boiler check was not deleted, because it is tied to a feature that is turned off. Turn that on first.');
    expect(selected()).toEqual(['a1', 'c1']);
  });

  it('looks whether records are still there when no answer came, and says only what it knows', async () => {
    const client = workspace(many(3), {});
    await show(client);
    await askAll();
    client.deleteFromBin.mockImplementationOnce(async () => { client.state.held = client.state.held.slice(2); throw lost; });
    await answer('Delete 3 for good');
    expect(notice()).toBe('2 records are no longer in the recycle bin, and were most likely deleted. No answer came for 1 record, still in the recycle bin. It may be deleted yet.');
    expect(selected()).toEqual(['r2']);
    // It went after all: the next try finds it gone.
    client.state.held = [row('x', 'Other')];
    await press('Delete for good');
    expect(notice()).toBe('1 record is no longer in the recycle bin, and was most likely deleted.');
    expect(client.deleteFromBin).toHaveBeenCalledTimes(1);
  });

  it('says it does not know when nobody can tell', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    for (const mock of [client.deleteFromBin, client.previewBinDeletion, client.listBin]) mock.mockImplementation(async () => { throw lost; });
    await answer('Delete 6 for good');
    expect(notice()).toBe('No answer came for 3 records, so they may have been deleted.');
    // Nor what the list still holds: rows that may be gone are not offered to restore.
    expect(boxes()).toHaveLength(0);
    expect(button('Try again')).toBeDefined();
  });

  it.each([
    [new ObjectsApiError('unavailable', 'auth.unauthenticated'), 'You are signed out, so 3 records were not deleted. Sign in, then try again.'],
    [new ObjectsApiError('denied', 'auth.permission_denied'), 'You no longer have permission to delete for good, so 3 records were not deleted.'],
    [new ObjectsApiError('unavailable', 'platform.unavailable'), '3 records were not deleted, because something went wrong. Try again in a moment.'],
  ])('says what a refusal of the whole left, and keeps it selected: %s', async (reason, told) => {
    const client = workspace();
    await show(client);
    await askAll();
    client.deleteFromBin.mockRejectedValue(reason);
    await answer('Delete 6 for good');
    expect(notice()).toBe(`Nothing was deleted. ${told}`);
    expect(selected()).toHaveLength(3);
  });

  it('stops before the next hundred, and says what is left', async () => {
    const client = workspace(many(250), {});
    const door = gate(client.deleteFromBin);
    await show(client);
    await askAll();
    await answer('Delete 250 for good');
    expect(words(container.querySelector('.bin-page__running p'))).toBe('Deleting for good: 0 of 250');
    expect(words(container.querySelector('.sr-only[role="status"]'))).toBe('Deleting for good: 0 of 250');
    await press('Stop');
    await door.open();
    expect(client.deleteFromBin).toHaveBeenCalledTimes(1);
    expect(notice()).toBe('100 records were deleted for good. Stopped, with 150 records not deleted.');
    expect(selected()).toHaveLength(150);
  });

  it('offers no Stop when everything was sent at once', async () => {
    const client = workspace();
    const door = gate(client.deleteFromBin);
    await show(client);
    await askAll();
    await answer('Delete 6 for good');
    expect(container.querySelector('.bin-page__running')).not.toBeNull();
    expect(button('Stop')).toBeUndefined();
    await door.open();
  });

  it('goes on while the member is on other pages, lets nothing else start, and is told once', async () => {
    const client = workspace(many(150), {});
    const stay = createStay();
    const door = gate(client.deleteFromBin);
    await show(client, {stay});
    await askAll();
    await answer('Delete 150 for good');
    again();
    await show(client, {stay});
    expect(words(container.querySelector('.bin-page__running p'))).toBe('A deletion you confirmed is still running. Deleting for good: 0 of 150');
    await press('Restore Record 0');
    await press('Empty bin');
    expect(client.undeleteRecord).not.toHaveBeenCalled();
    expect(client.binToEmpty).not.toHaveBeenCalled();
    again();
    await door.open();
    expect(client.deleteFromBin).toHaveBeenCalledTimes(2);
    await show(client, {stay});
    expect(notice()).toBe('150 records were deleted for good.');
  });
});

describe('what asks again', () => {
  const linkedChanged = (client: ReturnType<typeof workspace>, ids: string[]) => {
    const real = client.deleteFromBin.getMockImplementation()!;
    client.deleteFromBin.mockImplementationOnce(async records => {
      const done = await real(records.filter(({id}) => !ids.includes(id)));
      return {deleted: done.deleted, fates: records.map(({id}) => done.fates.find(item => item.id === id) ?? {id, linked: 0, code: 'recycle_bin.linked_changed'})};
    });
  };
  const reason = 'Boiler cover, Café Central was not deleted: more would go with it than you were told, or a record linked to it is not in the recycle bin.';

  it.each([
    ['cannot be counted', (client: ReturnType<typeof workspace>) => { client.previewBinDeletion.mockRejectedValue(lost); }],
    ['stays, says the new count', (client: ReturnType<typeof workspace>) => { client.state.codes.b1 = 'recycle_bin.feature_off'; }],
    ['would take no more than was shown', () => undefined],
  ])('keeps the first outcome and the reason, and opens no question, when what stayed %s', async (_, then) => {
    const client = workspace();
    const stay = createStay();
    await show(client, {stay});
    await askAll();
    linkedChanged(client, ['b1']);
    then(client);
    await answer('Delete 6 for good');
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(2);
    expect(question()).toBeNull();
    expect(notice()).toBe('2 records were deleted for good. 1 could not be deleted.');
    expect(words()).toContain(reason);
    expect(stay.last).toMatchObject({kind: 'delete', result: {deleted: 2}});
    expect(selected()).toEqual(['b1']);
    expect(button('Delete for good')?.getAttribute('aria-disabled')).toBeNull();
  });

  it('asks only about those with a higher number, with a count of their own', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    linkedChanged(client, ['b1', 'c1']);
    client.state.details.c1 = 2;
    await answer('Delete 6 for good');
    expect(says().slice(0, 3)).toEqual(['Delete 3 records for good?', expect.stringContaining('These were not deleted'), 'Yearly boiler check, and 2 linked records']);
    expect(words()).toContain(reason);
  });

  it('asks nothing after the member stopped it', async () => {
    const client = workspace(many(150));
    await show(client);
    await askAll();
    client.state.details.r1 = 4;
    const door = gate(client.deleteFromBin);
    linkedChanged(client, ['r1']);
    await answer('Delete 150 for good');
    await press('Stop');
    await door.open();
    expect(notice()).toBe('99 records were deleted for good. 1 could not be deleted. Stopped, with 50 records not deleted.');
    expect(question()).toBeNull();
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(2);
  });

  it('counts none that went with another in an earlier request a second time', async () => {
    const client = workspace(many(101), {details: {r0: 1}});
    await show(client);
    await askAll();
    const real = client.deleteFromBin.getMockImplementation()!;
    // The last one is a detail of the first, which the list could not say.
    client.deleteFromBin.mockImplementationOnce(async records => { const done = await real(records); client.state.held = []; return done; });
    await answer('Delete up to 102 for good');
    expect(notice()).toBe('101 records were deleted for good.');
  });
});

describe('a list that cannot be read afterwards', () => {
  it.each([
    ['part of it went and a lock came', new ObjectsApiError('conflict', 'storage.workspace_locked'), 1],
    ['a lock came first', new ObjectsApiError('conflict', 'storage.workspace_locked'), 0],
    ['nobody answered', lost, 0],
    ['all that was asked about went', null, 1],
  ])('is not shown as it was, once %s in an emptying', async (_, reason, at) => {
    const client = workspace(many(150));
    await show(client);
    await press('Empty bin');
    const real = client.emptyBin.getMockImplementation()!;
    let batch = 0;
    client.emptyBin.mockImplementation(async sent => { batch += 1; if (reason && batch > at) throw reason; return real(sent); });
    client.listBin.mockRejectedValue(lost);
    await answer('Delete 150 for good');
    expect(container.querySelectorAll('[data-bin-row]')).toHaveLength(0);
    expect(notice()).not.toBe('');
    client.listBin.mockResolvedValue({rows: [row('n1', 'New')], nextCursor: null});
    await press('Try again');
    expect(container.querySelectorAll('[data-bin-row]')).toHaveLength(1);
  });

  it('is not shown as it was after linked records went, which may have rows of their own', async () => {
    const detail = row('e1', 'Visit', {belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 1}});
    const client = workspace([...all, detail], {details: {b1: 1}});
    await show(client);
    await press('Select');
    await pick('Yearly boiler check');
    await press('Delete for good');
    client.listBin.mockRejectedValue(lost);
    await answer('Delete 1 for good');
    // Nothing went with this one: the rest is as it was.
    expect([...container.querySelectorAll('[data-bin-row]')].map(item => item.getAttribute('data-bin-row'))).toEqual(['a1', 'b1', 'e1']);
    await press('Select');
    await pick('Café Central');
    await press('Delete for good');
    await answer('Delete 2 for good');
    expect(notice()).toBe('2 records were deleted for good.');
    expect(container.querySelectorAll('[data-bin-row]')).toHaveLength(0);
    expect(button('Try again')).toBeDefined();
  });

  it('is not shown as it was after a lock, which may have come once the records were gone', async () => {
    const client = workspace();
    await show(client);
    await askAll();
    client.deleteFromBin.mockRejectedValue(new ObjectsApiError('conflict', 'storage.workspace_locked'));
    client.listBin.mockRejectedValue(lost);
    await answer('Delete 6 for good');
    expect(container.querySelectorAll('[data-bin-row]')).toHaveLength(0);
    expect(button('Try again')).toBeDefined();
  });

  it('says every reason in one announcement', async () => {
    const client = workspace([...all, tied], {codes: {a1: 'recycle_bin.feature_off', c1: 'recycle_bin.feature_off', d1: 'recycle_bin.feature_off'}});
    await show(client);
    await askAll();
    client.listBin.mockResolvedValue({rows: [row('n1', 'New')], nextCursor: null});
    await answer('Delete 4 for good');
    const told = [...container.querySelectorAll('[role="alert"]')].filter(item => words(item).includes('was not deleted'));
    expect(told).toHaveLength(1);
    expect(words(told[0]).match(/was not deleted/g)).toHaveLength(3);
  });
});

describe('a question whose time has passed', () => {
  it('does not open over the cover of locked files', async () => {
    const client = workspace();
    const door = gate(client.previewBinDeletion);
    await show(client);
    await askAll();
    await show(client, {locked: true});
    const opened = vi.spyOn(HTMLDialogElement.prototype, 'showModal');
    await door.open();
    expect([question(), opened.mock.calls.length]).toEqual([null, 0]);
    expect(container.querySelector<HTMLDialogElement>('.files-locked')?.open).toBe(true);
    await show(client);
    expect(question()).toBeNull();
    await press('Delete for good');
    expect(question()?.open).toBe(true);
    // One that was open is under the cover, and still there after it.
    await show(client, {locked: true});
    await show(client);
    expect(question()?.open).toBe(true);
    expect(client.deleteFromBin).not.toHaveBeenCalled();
  });

  it.each([
    ['searches', () => fill('input[type="search"]', 'Leak')],
    ['chooses who deleted it', () => fill('.bin-filters select:has(option[value="me"])', 'me')],
    ['opens the bin of one type', async () => { await act(async () => { goTo('custom:job'); }); }],
  ])('is not asked when the member %s while it counts', async (_, turn) => {
    const client = workspace();
    const door = gate(client.binToEmpty);
    await show(client);
    await press('Empty bin');
    expect(button('Empty bin')?.getAttribute('aria-busy')).toBe('true');
    await press('Search and filters');
    await turn();
    await settle();
    const signal = (client.binToEmpty.mock.calls as unknown as [AbortSignal][])[0]?.[0];
    await door.open();
    expect([question(), signal?.aborted]).toEqual([null, true]);
    await press('Restore Leak under the sink');
    expect(client.undeleteRecord).toHaveBeenCalledTimes(1);
  });

  it('goes with the list it was asked about', async () => {
    const client = workspace();
    await show(client);
    await press('Empty bin');
    expect(question()).not.toBeNull();
    await act(async () => { goTo('custom:job'); });
    await settle();
    expect(question()).toBeNull();
    expect(client.emptyBin).not.toHaveBeenCalled();
  });

  it('counts no further once the page is left', async () => {
    const client = workspace(many(150));
    const door = gate(client.previewBinDeletion);
    await show(client);
    await askAll();
    again();
    await door.open();
    expect(client.previewBinDeletion).toHaveBeenCalledTimes(1);
  });
});

describe('the question on the screen', () => {
  it('gives Cancel the focus without moving what it says, and lets the keyboard scroll that alone', async () => {
    const focus = vi.spyOn(HTMLElement.prototype, 'focus');
    vi.spyOn(HTMLElement.prototype, 'scrollHeight', 'get').mockImplementation(function (this: HTMLElement) { return this.classList.contains('ui-question__body') ? 500 : 0; });
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(200);
    await show(workspace());
    await askAll();
    const at = focus.mock.contexts.findIndex(element => words(element as Element) === 'Cancel' && question()?.contains(element as Element));
    expect(focus.mock.calls[at]).toEqual([{preventScroll: true}]);
    expect(question()?.querySelector('.ui-question__body')?.getAttribute('tabindex')).toBe('0');
    expect(question()?.querySelector('.ui-question__body h2, .ui-question__body button')).toBeNull();
  });
});

describe('emptying the bin', () => {
  it('asks about the whole bin, with what the page does not show and what stays', async () => {
    const client = workspace();
    client.binToEmpty.mockResolvedValue({cutoff: 'c', fingerprint: 'fc', count: 214, linked: 31, unrestorable: 6, staying: 2});
    await show(client);
    await press('Empty bin');
    expect(says()).toEqual([
      'Empty the whole recycle bin?',
      'All 214 records go, also those this page does not show.',
      '31 of them were deleted with another record, and have no row of their own.',
      '6 of them are of a type that was deleted: they are not listed, and could not be restored.',
      '2 records stay, because they are tied to a feature that is turned off.',
      'What is deleted from now on stays.',
      undo, 'Delete 214 for good', 'Cancel',
    ]);
    expect(words(document.activeElement)).toBe('Cancel');
    await answer('Cancel');
    expect(client.emptyBin).not.toHaveBeenCalled();
    expect(words(document.activeElement)).toBe('Empty bin');
  });

  it('goes batch after batch, says how far it is, and that the bin is empty', async () => {
    const client = workspace(many(250));
    const door = gate(client.emptyBin, 2);
    await show(client);
    await press('Empty bin');
    await answer('Delete 250 for good');
    expect(words(container.querySelector('.bin-page__running p'))).toBe('Deleting for good: 100 of 250');
    expect(button('Stop')).toBeDefined();
    await door.open();
    expect(client.emptyBin.mock.calls.map(([sent]) => sent)).toEqual([{cutoff: 'now', count: 250, fingerprint: 'print'}, {cutoff: 'now', count: 150, cursor: 'after-150'}, {cutoff: 'now', count: 50, cursor: 'after-50'}]);
    expect(notice()).toBe('250 records were deleted for good.');
    expect(words()).toContain('The recycle bin is empty');
    expect(document.activeElement?.tagName).toBe('H1');
  });

  it('says what stayed and why', async () => {
    const client = workspace([...all, tied]);
    await show(client);
    client.binToEmpty.mockResolvedValueOnce({cutoff: 'c', fingerprint: 'fc', count: 3, linked: 0, unrestorable: 0, staying: 1});
    await press('Empty bin');
    client.emptyBin.mockImplementationOnce(async () => { client.state.held = [tied, row('n1', 'New')]; return {deleted: 3, featureOff: 1, remaining: 0, nextCursor: null}; });
    client.binToEmpty.mockResolvedValueOnce({cutoff: 'd', fingerprint: 'fd', count: 1, linked: 0, unrestorable: 0, staying: 1});
    await answer('Delete 3 for good');
    expect(notice()).toBe('3 records were deleted for good. 1 record is still here: it was deleted after you were asked, or something linked to it was. 1 record stays, because it is tied to a feature that is turned off.');
    expect(container.querySelectorAll('[data-bin-row]')).toHaveLength(2);
  });

  it('asks nothing when everything in it stays', async () => {
    const client = workspace([tied]);
    client.binToEmpty.mockResolvedValue({cutoff: 'c', fingerprint: 'fc', count: 0, linked: 0, unrestorable: 0, staying: 1});
    await show(client);
    await press('Empty bin');
    expect(question()).toBeNull();
    expect(notice()).toBe('Nothing was deleted. 1 record stays, because it is tied to a feature that is turned off.');
  });

  it('asks again with the new number when the bin changed, and deletes nothing by itself', async () => {
    const client = workspace();
    await show(client);
    await press('Empty bin');
    client.state.held = [...client.state.held, row('n1', 'New')];
    await answer('Delete 3 for good');
    expect(client.emptyBin).toHaveBeenCalledTimes(1);
    expect(client.state.held).toHaveLength(4);
    expect(notice()).toBe('Nothing was deleted. The recycle bin changed meanwhile, so 4 records were not deleted.');
    expect(says().slice(0, 3)).toEqual(['Empty the whole recycle bin?', 'The recycle bin changed meanwhile. Check the new count.', 'All 4 records go, also those this page does not show.']);
    await answer('Delete 4 for good');
    expect(notice()).toBe('4 records were deleted for good.');
  });

  it.each([
    [lost, 'No answer came for the last part, so more may have been deleted. 50 records are still in the recycle bin.'],
    [new ObjectsApiError('conflict', 'storage.workspace_locked'), 'The phone was locked before it was through, so some records may not have been deleted. 50 records are still in the recycle bin.'],
  ])('keeps what was done when it is cut short: %s', async (reason, told) => {
    const client = workspace(many(150));
    await show(client);
    await press('Empty bin');
    const real = client.emptyBin.getMockImplementation()!;
    client.emptyBin.mockImplementationOnce(real).mockRejectedValueOnce(reason);
    await answer('Delete 150 for good');
    expect(client.emptyBin).toHaveBeenCalledTimes(2);
    expect(notice()).toBe(`100 records were deleted for good. ${told}`);
    expect(button('Empty bin')?.getAttribute('aria-disabled')).toBeNull();
  });

  it('claims nothing of a lock that came first: the batch may have gone all the same', async () => {
    const client = workspace();
    await show(client);
    await press('Empty bin');
    client.emptyBin.mockRejectedValueOnce(new ObjectsApiError('conflict', 'storage.workspace_locked'));
    client.binToEmpty.mockRejectedValueOnce(lost);
    await answer('Delete 3 for good');
    expect(notice()).toBe('The phone was locked before it was through, so some records may not have been deleted.');
    again();
    const other = workspace();
    await show(other);
    await askAll();
    other.deleteFromBin.mockRejectedValueOnce(new ObjectsApiError('conflict', 'storage.workspace_locked'));
    await answer('Delete 6 for good');
    expect(notice()).toBe('The phone was locked before it was through, so some records may not have been deleted.');
    expect(selected()).toHaveLength(3);
  });

  it('tells a server that could not from one that never answered, on the first request too', async () => {
    for (const [reason, told] of [
      [lost, 'No answer came, so some of it may have been deleted. 3 records are still in the recycle bin.'],
      [new ObjectsApiError('unavailable', 'platform.unavailable'), '3 records were not deleted, because something went wrong. Try again in a moment.'],
    ] as const) {
      const client = workspace();
      await show(client);
      await press('Empty bin');
      client.emptyBin.mockRejectedValueOnce(reason);
      await answer('Delete 3 for good');
      expect(notice()).toBe(told);
      again();
    }
  });

  it('says that nothing is left when somebody else emptied it, before the question or after', async () => {
    const told = 'Nothing was deleted. There is nothing left to delete: the recycle bin changed meanwhile.';
    const client = workspace();
    await show(client);
    await press('Empty bin');
    client.state.held = [];
    await answer('Delete 3 for good');
    expect([notice(), question()]).toEqual([told, null]);
    expect(words()).toContain('The recycle bin is empty');
    again();
    client.state.held = [...all];
    await show(client);
    client.state.held = [];
    await press('Empty bin');
    expect([notice(), question()]).toEqual([told, null]);
    expect(words()).toContain('The recycle bin is empty');
  });

  it('does not say that nothing is left above records that are: a clock set back keeps them from being counted', async () => {
    const client = workspace();
    const none = {cutoff: 'c', fingerprint: 'fc', count: 0, linked: 0, unrestorable: 0, staying: 0};
    client.binToEmpty.mockResolvedValueOnce(none);
    await show(client);
    await press('Empty bin');
    expect([notice(), question(), container.querySelectorAll('[data-bin-row]').length]).toEqual(['Nothing was deleted.', null, 3]);
    await press('Empty bin');
    client.emptyBin.mockRejectedValueOnce(new ObjectsApiError('conflict', 'recycle_bin.changed'));
    client.binToEmpty.mockResolvedValueOnce(none);
    await answer('Delete 3 for good');
    expect([notice(), question(), container.querySelectorAll('[data-bin-row]').length]).toEqual(['Nothing was deleted.', null, 3]);
  });

  it('does not ask again over a list the member has filtered meanwhile', async () => {
    const client = workspace(many(150));
    const door = gate(client.emptyBin, 2);
    await show(client);
    await press('Empty bin');
    await answer('Delete 150 for good');
    client.state.held = [...client.state.held, row('n1', 'New')];
    await act(async () => { goTo('custom:job'); });
    await settle();
    await door.open();
    expect(notice()).toContain('The recycle bin changed meanwhile, so 51 records were not deleted.');
    expect(question()).toBeNull();
  });

  it('nor over one they are typing a search for', async () => {
    const client = workspace(many(150));
    const door = gate(client.emptyBin, 2);
    await show(client);
    await press('Empty bin');
    await answer('Delete 150 for good');
    client.state.held = [...client.state.held, row('n1', 'New')];
    await press('Search and filters');
    await fill('input[type="search"]', 'Leak');
    await door.open();
    expect(notice()).toContain('The recycle bin changed meanwhile');
    expect(question()).toBeNull();
  });

  it('is not offered once a search is typed, before the list has it', async () => {
    await show(workspace());
    await press('Search and filters');
    await fill('input[type="search"]', 'Leak');
    await press('Hide search and filters');
    expect(button('Empty bin')).toBeUndefined();
  });

  it('shows nothing that a read begun before the yes brings', async () => {
    const client = workspace(many(60));
    const later = {open: () => undefined as void};
    client.listBin.mockImplementation(async ({cursor}: BinQuery) => {
      if (!cursor) return {rows: client.state.held, nextCursor: 'more'};
      await new Promise<void>(resolve => { later.open = resolve; });
      return {rows: [row('late', 'Late')], nextCursor: null};
    });
    await show(client);
    await press('Show more');
    await press('Empty bin');
    const door = gate(client.emptyBin);
    await answer('Delete 60 for good');
    await act(async () => { later.open(); });
    await settle();
    expect(words()).not.toContain('Late');
    await door.open();
  });

  it('is told when the member is back, without a question they did not ask for', async () => {
    const client = workspace(many(150));
    const stay = createStay();
    const door = gate(client.emptyBin, 2);
    await show(client, {stay});
    await press('Empty bin');
    await answer('Delete 150 for good');
    again();
    client.state.held = [...client.state.held, row('n1', 'New')];
    await door.open();
    await show(client, {stay});
    expect(notice()).toBe('100 records were deleted for good. The recycle bin changed meanwhile, so 51 records were not deleted.');
    expect(question()).toBeNull();
  });

  it('speaks Portuguese', async () => {
    const client = workspace();
    client.binToEmpty.mockResolvedValueOnce({cutoff: 'c', fingerprint: 'fc', count: 3, linked: 1, unrestorable: 1, staying: 2});
    await show(client, {language: 'pt-PT'});
    await press('Esvaziar');
    expect(says()).toEqual(['Esvaziar toda a reciclagem?', 'São eliminados todos os 3 registos, mesmo os que esta página não mostra.', '1 deles foi eliminado com outro registo e não tem linha própria.', '1 deles é de um tipo que foi eliminado: não aparece na lista e já não podia ser restaurado.', '2 registos ficam, porque estão associados a uma funcionalidade desativada.', 'O que for eliminado a partir de agora fica na reciclagem.', 'O histórico deles também é eliminado. Esta ação não pode ser anulada. Se houver uma cópia de segurança anterior, os registos continuam nessa cópia.', 'Eliminar 3 definitivamente', 'Cancelar']);
    await answer('Cancelar');
    await press('Selecionar');
    await press('Selecionar todos os visíveis');
    await press('Eliminar definitivamente');
    expect(says().slice(0, 4)).toEqual(['Eliminar 6 registos definitivamente?', 'Leak under the sink', 'Boiler cover, Café Central, e 3 registos ligados', 'Yearly boiler check']);
    await answer('Eliminar 6 definitivamente');
    expect(notice()).toBe('6 registos foram eliminados definitivamente.');
  });
});
