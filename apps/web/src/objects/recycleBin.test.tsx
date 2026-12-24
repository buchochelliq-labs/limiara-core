// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient} from './api';
import type {BinPage, BinQuery, BinRow} from './bin';
import {RecycleBinPage} from './RecycleBin';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const ME = 'u-me';
const rui = {id: 'u-rui', name: 'Rui Leal'};
const row = (id: string, name: string, day: number, more: Partial<BinRow> = {}): BinRow => ({id, object: 'custom:job', label: 'Job', name, version: 2, deletedAt: `2026-12-${day}T10:30:00Z`, deletedBy: {id: ME, name: 'Marta Lopes'}, keptUntil: `2027-01-${String(day - 16).padStart(2, '0')}T12:00:00Z`, keptReason: null, canRestore: true, linked: 0, belongsTo: null, ...more});
const leak = row('a1', 'Leak under the sink', 24);
const cover = row('b1', 'Boiler cover', 23, {object: 'custom:plan', label: 'Plan', deletedBy: rui, linked: 3});
const joao = row('c1', 'João Ferreira', 21, {object: 'custom:client', label: 'Customer', deletedBy: null});
const all = [leak, cover, joao];

let root: Root;
let container: HTMLDivElement;
let narrow: boolean;
const navigated: [string, unknown][] = [];

beforeEach(() => {
  narrow = true;
  navigated.length = 0;
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({
    get matches() { return narrow; }, media: query, onchange: null,
    addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false,
  }) as unknown as MediaQueryList);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});
const again = () => { act(() => root.unmount()); root = createRoot(container); };

type Outcome = ObjectsApiError | {restored: number; skipped: number} | null;

/** A workspace with `rows` in its bin; an undelete takes one out, or fails as `outcomes` says. */
function workspace(rows: BinRow[] = all, outcomes: Record<string, Outcome> = {}) {
  const state = {held: [...rows]};
  const client = {
    ...createFixtureObjectsClient(),
    listBin: vi.fn(async ({type, search, mine, sort}: BinQuery): Promise<BinPage> => {
      const found = state.held.filter(item => (!type || item.object === type) && (!search || item.name.toLowerCase().includes(search.toLowerCase())) && (!mine || item.deletedBy?.id === ME));
      const by = (item: BinRow) => sort === 'name' ? item.name : item.deletedAt;
      found.sort((one, other) => (sort === '-deleted_at' ? -1 : 1) * by(one).localeCompare(by(other)));
      return {rows: found, nextCursor: null};
    }),
    binTypes: vi.fn(async () => [...new Map(state.held.map(item => [item.object, {object: item.object, label: item.label, pluralLabel: `${item.label}s`}])).values()]),
    undeleteRecord: vi.fn(async (_object: string, id: string, version: number) => {
      const outcome = outcomes[id] ?? null;
      if (outcome instanceof ObjectsApiError) throw outcome;
      const found = state.held.find(item => item.id === id);
      if (!found) throw new ObjectsApiError('missing', 'resource.unavailable');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      state.held = state.held.filter(item => item.id !== id).map(item => item.belongsTo !== null && item.belongsTo !== 'unnamed' && item.belongsTo.id === id ? {...item, belongsTo: null, canRestore: true} : item);
      return {lookupsRestored: outcome} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>;
    }),
  };
  return Object.assign(client, {state});
}

const settle = () => act(async () => { for (let turn = 0; turn < 4; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
type Options = {language?: string; type?: string; onDevice?: boolean; ownPages?: string[]};
function Page({client, type: first, ...options}: Options & {client: ObjectsClient}) {
  // The address holds the type, as in the shell.
  const [type, setType] = useState(first);
  return <RecycleBinPage client={client} memberId={ME} type={type} {...options} onNavigate={(route, how) => { navigated.push([route, how]); setType(new URL(route, 'http://x').searchParams.get('type') ?? undefined); }} />;
}
async function show(client: ObjectsClient, {language = 'en-GB', ...options}: Options = {}) {
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><Page client={client} {...options} /></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (container.querySelector('h1')?.textContent !== (language === 'pt-PT' ? 'Reciclagem' : 'Recycle bin')) throw new Error('not yet'); });
  await settle();
}
const words = (element: Element | null | undefined = container) => (element?.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const nameOf = (element: Element) => element.getAttribute('aria-label') ?? words(element);
const button = (name: string) => [...container.querySelectorAll('button')].find(item => nameOf(item) === name);
const press = async (name: string) => { const found = button(name); if (!found) throw new Error(`no button ${name} in ${[...container.querySelectorAll('button')].map(nameOf).join(', ')}`); found.focus(); await act(async () => { found.click(); }); await settle(); };
const rowsShown = () => [...container.querySelectorAll('[data-bin-row]')];
const rowOf = (name: string) => rowsShown().find(item => words(item.querySelector('bdi')).includes(name));
const box = (name: string) => rowOf(name)?.querySelector<HTMLInputElement>('input[type="checkbox"]');
const tick = async (name: string) => { await act(async () => { box(name)?.click(); }); };
const field = (label: string) => { const found = [...container.querySelectorAll('label')].find(item => words(item) === label); return document.getElementById(found?.htmlFor ?? '') as HTMLInputElement | HTMLSelectElement | null; };
async function set(label: string, value: string) {
  const control = field(label);
  if (!control) throw new Error(`no field ${label}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set?.call(control, value);
    control.dispatchEvent(new Event(control.tagName === 'SELECT' ? 'change' : 'input', {bubbles: true}));
  });
  if (control.tagName !== 'SELECT') await act(async () => { await new Promise(resolve => setTimeout(resolve, 320)); });
  await settle();
}
/** What a screen reader is told by itself. */
const spoken = () => [...container.querySelectorAll('[role="alert"], [role="status"], [aria-live]')].map(item => words(item)).filter(Boolean);
const lines = (name: string) => [...rowOf(name)?.querySelectorAll('.bin-row__name, .bin-row__line') ?? []].map(item => words(item));

describe('the list', () => {
  it('shows each record’s name, type, who deleted it and the day it is kept until', async () => {
    const client = workspace();
    await show(client);
    expect(client.listBin).toHaveBeenCalledWith({sort: '-deleted_at', limit: 50, cursor: undefined}, expect.anything());
    expect(container.querySelector('table')).toBeNull();
    expect(words(container.querySelector('.page-header'))).toBe('Recycle binEverything deleted in this workspace that you can see. Records are removed for good after 15 days.');
    expect(rowsShown()).toHaveLength(3);
    expect(lines('Leak')).toEqual(['Leak under the sink', 'Job · deleted by you', 'Kept until 8 January']);
    expect(lines('Boiler cover')).toEqual(['Boiler cover', 'and 3 linked records', 'Plan · deleted by Rui Leal', 'Kept until 7 January']);
    // Nobody is named when nothing says who.
    expect(lines('João')).toEqual(['João Ferreira', 'Customer · deleted', 'Kept until 5 January']);
    // A deleted record has no page to open; what deletes for good is not here yet.
    expect(container.querySelector('.bin-rows a')).toBeNull();
    expect(words()).not.toMatch(/for good\b(?! after)|Empty bin/);
  });

  it('is a table on a wide screen, with the filters open', async () => {
    narrow = false;
    await show(workspace());
    expect(container.querySelector('.bin-rows')).toBeNull();
    expect([...container.querySelectorAll('thead th')].map(words)).toEqual(['Name', 'Record type', 'Deleted by', 'Kept until', 'Actions']);
    expect([...rowOf('Boiler cover')?.children ?? []].map(words)).toEqual(['Boiler coverand 3 linked records', 'Plan', 'Rui Leal', '7 January', 'Restore']);
    expect(words(rowOf('Leak')?.children[2])).toBe('Me');
    expect(container.querySelector('form')?.hidden).toBe(false);
    await press('Select');
    expect(box('Leak')?.getAttribute('aria-label')).toBe('Select Leak under the sink');
  });

  it('says why there is no day, only where the answer does', async () => {
    await show(workspace([row('a', 'One', 24, {keptUntil: null, keptReason: 'no_removal_date'}), row('b', 'Two', 23, {keptUntil: null, keptReason: 'feature_off'}), row('c', 'Three', 22, {keptUntil: null})]));
    expect(lines('One').at(-1)).toBe('No removal date yet');
    expect(lines('Two').at(-1)).toBe('Kept until a feature it is tied to is turned on again');
    expect(lines('Three')).toEqual(['Three', 'Job · deleted by you']);
  });

  it('offers no button where the member may not restore, and hints at nothing', async () => {
    await show(workspace([row('a', 'One', 24, {canRestore: false}), row('b', 'Two', 23, {canRestore: false, belongsTo: 'unnamed'})]));
    expect([...container.querySelectorAll('.bin-row button')]).toHaveLength(0);
    expect(button('Select')).toBeUndefined();
    expect(lines('Two')).toContain('Cannot be restored now: something it belongs to is deleted or unavailable.');
  });

  it('shows names as text only', async () => {
    await show(workspace([row('a', '<img src=x onerror=alert(1)>', 24, {label: '<b>x</b>', deletedBy: {id: 'z', name: '<i>y</i>'}})]));
    expect(container.querySelector('.bin-rows img, .bin-rows b, .bin-rows i')).toBeNull();
  });

  it('shows more, keeps what it had, and moves to the first new row', async () => {
    const client = workspace();
    client.listBin.mockImplementation(async ({cursor}) => cursor ? {rows: [joao], nextCursor: null} : {rows: [leak, cover], nextCursor: 'next'});
    // A page is full at 50 rows; here the first read ends once it has asked for enough.
    client.listBin.mockImplementationOnce(async () => ({rows: Array.from({length: 50}, (_, index) => row(`r${index}`, `Record ${index}`, 24)), nextCursor: 'next'}));
    await show(client);
    expect(rowsShown()).toHaveLength(50);
    await press('Show more');
    expect(rowsShown()).toHaveLength(51);
    expect(nameOf(document.activeElement!)).toBe('Restore João Ferreira');
    expect(button('Show more')).toBeUndefined();
  });
});

describe('search, filters and sort', () => {
  it('fold on a phone, say when they are in use, and clear', async () => {
    const client = workspace();
    await show(client);
    expect(container.querySelector('form')?.hidden).toBe(true);
    await press('Search and filters');
    expect(button('Hide search and filters')?.getAttribute('aria-expanded')).toBe('true');
    expect(button('Clear')).toBeUndefined();
    await set('Search by name', ' boiler ');
    expect(client.listBin).toHaveBeenLastCalledWith({search: 'boiler', sort: '-deleted_at', limit: 50, cursor: undefined}, expect.anything());
    expect(rowsShown()).toHaveLength(1);
    expect(spoken()).toEqual(['1 record shown.']);
    await press('Hide search and filters');
    expect(button('Search and filters (in use)')).toBeDefined();
    await press('Search and filters (in use)');
    await press('Clear');
    expect(field('Search by name')?.value).toBe('');
    expect(rowsShown()).toHaveLength(3);
  });

  it('says it is still searching, and when it stops short offers to keep looking', async () => {
    const client = workspace();
    let finish: () => void = () => undefined;
    client.listBin.mockImplementationOnce(async () => ({rows: [], nextCursor: 'c0'}));
    client.listBin.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve({rows: [], nextCursor: 'c1'}); }));
    let next = 1;
    client.listBin.mockImplementation(async () => ({rows: [], nextCursor: `c${next += 1}`}));
    await show(client);
    expect(words()).toContain('Still searching…');
    expect(words()).not.toContain('The recycle bin is empty');
    await act(async () => { finish(); });
    await settle();
    expect(words()).toContain('Nothing found yet, and there is more to look through.');
    expect(words()).not.toMatch(/is empty|Nothing found(?! yet)|Still searching/);
    client.listBin.mockImplementation(async () => ({rows: [joao], nextCursor: null}));
    await press('Keep looking');
    expect(rowsShown()).toHaveLength(1);
    expect(nameOf(document.activeElement!)).toBe('Restore João Ferreira');
    expect(button('Keep looking')).toBeUndefined();
  });

  it('chooses a type through the address, whose types are those with a record shown', async () => {
    const client = workspace();
    await show(client);
    await press('Search and filters');
    expect([...field('Record type')?.querySelectorAll('option') ?? []].map(words)).toEqual(['Every type', 'Job', 'Plan', 'Customer']);
    await set('Record type', 'custom:plan');
    expect(navigated).toEqual([['/recycle-bin?type=custom%3Aplan', {replace: true}]]);
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1']);
    await press('Clear');
    expect(navigated.at(-1)).toEqual(['/recycle-bin', {replace: true}]);
  });

  it('opens with the type an address names, naming it even when it has nothing here', async () => {
    const client = workspace();
    await show(client, {type: 'custom:project'});
    expect(client.listBin).toHaveBeenCalledWith(expect.objectContaining({type: 'custom:project'}), expect.anything());
    const chosen = field('Record type') as HTMLSelectElement;
    expect(words(chosen.selectedOptions[0])).toBe('Project');
    expect(words()).toContain('Nothing found');
    await press('Clear search and filters');
    expect(rowsShown()).toHaveLength(3);
  });

  it('keeps only the member’s own, and sorts', async () => {
    const client = workspace();
    await show(client);
    await press('Search and filters');
    await set('Deleted by', 'me');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['a1']);
    await set('Deleted by', '');
    expect([...field('Sort')?.querySelectorAll('option') ?? []].map(words)).toEqual(['Deleted last first', 'Next to be removed', 'Name']);
    await set('Sort', 'deleted_at');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['c1', 'b1', 'a1']);
    await set('Sort', 'name');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1', 'c1', 'a1']);
  });
});

describe('restoring one', () => {
  it('announces it once and moves to the next row, then to the heading', async () => {
    const client = workspace();
    await show(client);
    await press('Restore Leak under the sink');
    expect(client.undeleteRecord).toHaveBeenCalledWith('custom:job', 'a1', 2);
    expect(spoken()).toEqual(['Leak under the sink was restored.']);
    expect(nameOf(document.activeElement!)).toBe('Restore Boiler cover');
    // The last row: the one before it is next.
    await press('Restore João Ferreira');
    expect(nameOf(document.activeElement!)).toBe('Restore Boiler cover');
    await press('Restore Boiler cover');
    expect(document.activeElement).toBe(container.querySelector('h1'));
    expect(words()).toContain('The recycle bin is empty');
  });

  it('says what became of links to it', async () => {
    await show(workspace(all, {a1: {restored: 2, skipped: 1}}));
    await press('Restore Leak under the sink');
    expect(container.querySelector('.bin-page__notice')?.textContent).toMatch(/^Leak under the sink was restored\. 2 links to it were restored\. 1 link was not restored/);
  });

  it('says why not at its row, once, keeps the focus, and clears it when it works', async () => {
    for (const [reason, text] of [
      [new ObjectsApiError('conflict', 'records.duplicate_value'), 'Boiler cover could not be restored because another record now uses one of its unique values.'],
      [new ObjectsApiError('conflict', 'records.version_conflict'), 'Boiler cover was not restored, because it changed while you were looking at it. Check it, then try again.'],
      [new ObjectsApiError('denied', 'auth.permission_denied'), 'You do not have permission to restore Boiler cover.'],
      [new ObjectsApiError('missing', 'resource.unavailable'), 'Boiler cover could not be restored: it is no longer in the recycle bin, or you can no longer see it.'],
      [new ObjectsApiError('unavailable'), 'Boiler cover could not be restored. Try again in a moment.'],
    ] as const) for (const compact of [true, false]) {
      narrow = compact;
      const client = workspace(all, {b1: reason});
      await show(client);
      await press('Restore Boiler cover');
      expect(spoken()).toEqual([text]);
      expect(rowOf('Boiler cover')?.querySelector('[role="alert"]')?.textContent).toBe(text);
      expect(nameOf(document.activeElement!)).toBe('Restore Boiler cover');
      client.undeleteRecord.mockImplementationOnce(async () => { client.state.held = client.state.held.filter(item => item.id !== 'b1'); return {lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>; });
      await press('Restore Boiler cover');
      expect(spoken()).toEqual(['Boiler cover was restored.']);
      again();
    }
  });

  it('reads the list again after a refusal, so the next try has the record as it is now', async () => {
    const client = workspace();
    await show(client);
    client.state.held = client.state.held.map(item => item.id === 'b1' ? {...item, name: 'Boiler cover 2027', version: 7} : item);
    await press('Restore Boiler cover');
    expect(client.undeleteRecord).toHaveBeenLastCalledWith('custom:plan', 'b1', 2);
    expect(words(container.querySelector('[role="alert"]'))).toContain('changed while you were looking at it');
    await press('Restore Boiler cover 2027');
    expect(client.undeleteRecord).toHaveBeenLastCalledWith('custom:plan', 'b1', 7);
    expect(rowOf('Boiler cover')).toBeUndefined();
  });

  it('restores a record with the master it belongs to, the master first', async () => {
    const visit = row('v1', 'January', 20, {object: 'custom:visit', label: 'Visit', canRestore: false, belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    const client = workspace([visit, cover]);
    await show(client);
    expect(lines('January')).toEqual(['January', 'Visit · deleted by you', 'Belongs to Boiler cover, also deleted', 'Kept until 4 January']);
    expect(words(button('Restore both Boiler cover and January'))).toBe('Restore both');
    await press('Restore both Boiler cover and January');
    expect(client.undeleteRecord.mock.calls.map(call => call[1])).toEqual(['b1', 'v1']);
    expect(spoken()).toEqual(['2 records were restored.']);
  });

  it('says so when the master could not be, at the record it was restored for', async () => {
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'zz', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    await show(workspace([visit], {zz: new ObjectsApiError('conflict', 'records.duplicate_value'), v1: new ObjectsApiError('conflict', 'records.master_deleted')}));
    await press('Restore both Boiler cover and January');
    expect([...container.querySelectorAll('[role="alert"] .bin-row__why')].map(words)).toEqual([
      'Boiler cover could not be restored because another record now uses one of its unique values.',
      'January could not be restored because something it belongs to is deleted or unavailable.',
    ]);
  });

  // Undeleting answers `records.master_deleted` alike for a master in the bin and one hidden with
  // its feature turned off, so the page may not send the member to look for it in the bin.
  it('does not say a master is in the bin when a feature turned off may hide it', async () => {
    const refused = new ObjectsApiError('conflict', 'records.master_deleted');
    await show(workspace([leak, row('t1', 'Slates', 22, {keptUntil: null, keptReason: 'feature_off'})], {a1: refused, t1: refused}));
    await press('Restore Leak under the sink');
    expect(spoken()).toEqual(['Leak under the sink could not be restored because something it belongs to is deleted or unavailable.']);
    // Those who may know why are told what may help.
    await press('Restore Slates');
    expect(spoken()).toEqual(['Slates could not be restored because something it belongs to is deleted, or is in a feature that is turned off. Restore it or turn the feature on, then try again.']);
    expect(words()).not.toContain('is in the recycle bin');
  });
});

describe('restoring several', () => {
  it('selects rows, announces the count, and restores the latest deleted first whatever the order ticked', async () => {
    const client = workspace();
    await show(client);
    await press('Select');
    expect(nameOf(document.activeElement!)).toBe('Select all shown');
    expect(words(container.querySelector('.page-header p'))).toBe('None selected');
    expect(button('Restore 0')?.disabled).toBe(true);
    await tick('João');
    await tick('Leak');
    // The whole row is the label.
    expect(words(box('Leak')?.closest('label'))).toContain('Leak under the sink');
    expect(spoken()).toEqual(['2 selected']);
    await press('Restore 2');
    expect(client.undeleteRecord.mock.calls.map(call => call[1])).toEqual(['a1', 'c1']);
    expect(spoken()).toEqual(['2 records were restored.']);
    expect(container.querySelector('input[type="checkbox"]')).toBeNull();
    expect(nameOf(document.activeElement!)).toBe('Restore Boiler cover');
  });

  it('selects all shown, and Cancel gives the focus back', async () => {
    await show(workspace([...all, row('n1', 'Not mine', 20, {canRestore: false})]));
    await press('Select');
    await press('Select all shown');
    expect(spoken()).toEqual(['3 selected']);
    expect(rowOf('Not mine')?.querySelector('input')).toBeNull();
    await press('Cancel');
    expect(nameOf(document.activeElement!)).toBe('Select');
    expect(spoken()).toEqual([]);
  });

  it('counts a master that must come too', async () => {
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    await show(workspace([visit, cover]));
    await press('Select');
    await tick('January');
    expect(spoken()).toEqual(['1 selected, and 1 it needs']);
    expect(button('Restore 2')).toBeDefined();
  });

  it('counts what was and was not restored, keeps each failure selected with its reason, and moves to the first', async () => {
    for (const compact of [true, false]) {
      narrow = compact;
      const client = workspace([...all, row('d1', 'Fourth', 19)], {b1: new ObjectsApiError('conflict', 'records.duplicate_value'), d1: new ObjectsApiError('denied'), a1: {restored: 1, skipped: 2}});
      await show(client);
      await press('Select');
      await press('Select all shown');
      await press('Restore 4');
      expect(client.undeleteRecord).toHaveBeenCalledTimes(4);
      expect(words(container.querySelector('.bin-page__notice'))).toBe('2 restored, 2 could not be. 1 link was put back. 2 links were not restored because the linking record changed or is in the recycle bin.');
      expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1', 'd1']);
      expect(box('Boiler cover')?.checked && box('Fourth')?.checked).toBe(true);
      expect(document.activeElement).toBe(box('Boiler cover'));
      expect(words(document.getElementById(box('Boiler cover')?.getAttribute('aria-describedby') ?? ''))).toBe('Boiler cover could not be restored because another record now uses one of its unique values.');
      // Counted once, not spoken row by row.
      expect(container.querySelector('[role="alert"]')).toBeNull();
      again();
    }
  });

  it('says why a record that has left the bin meanwhile was not restored', async () => {
    const client = workspace();
    await show(client);
    await press('Select');
    await tick('Leak');
    client.state.held = client.state.held.filter(item => item.id !== 'a1');
    await press('Restore 1');
    expect(words(container.querySelector('.bin-page__notice'))).toBe('None restored, 1 could not be.');
    expect(words(container.querySelector('[role="alert"]'))).toContain('it is no longer in the recycle bin');
    expect(container.querySelector('input[type="checkbox"]')).toBeNull();
    expect(nameOf(document.activeElement!)).toBe('Restore Boiler cover');
  });

  it('starts nothing twice while a restore runs', async () => {
    const client = workspace();
    let finish = () => undefined as void;
    client.undeleteRecord.mockImplementation(() => new Promise(resolve => { finish = () => resolve({lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>); }));
    await show(client);
    await press('Restore Leak under the sink');
    await press('Restore Boiler cover');
    expect(client.undeleteRecord).toHaveBeenCalledTimes(1);
    expect(button('Restore Leak under the sink')?.getAttribute('aria-disabled')).toBe('true');
    await act(async () => { finish(); });
  });
});

describe('the text', () => {
  // People say a control's name to voice control and find text on a page by typing it, so no mark
  // they cannot see may be in a name, a heading or a message (ADR 0042 §9).
  it('has no marks nobody can see', async () => {
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    for (const compact of [true, false]) {
      narrow = compact;
      await show(workspace([...all, visit], {b1: new ObjectsApiError('conflict', 'records.duplicate_value')}), {ownPages: ['People', 'Organisations'], onDevice: true});
      await press('Restore Boiler cover');
      await press('Restore Leak under the sink');
      expect(container.innerHTML).not.toMatch(/[\u2066-\u2069]/);
      await press('Select');
      await tick('January');
      expect(container.innerHTML).not.toMatch(/[\u2066-\u2069]/);
      again();
    }
  });
});

/** Each state of ADR 0056 §8: what it says in English and in Portuguese. */
const states: [string, () => ObjectsClient, Options, [string, string][]][] = [
  ['loading', () => ({...workspace(), listBin: () => new Promise<BinPage>(() => undefined)}), {}, [['Loading the recycle bin', 'A carregar a reciclagem']]],
  ['failed', () => ({...workspace(), listBin: async () => { throw new ObjectsApiError('unavailable'); }}), {}, [['The recycle bin could not be loaded. Try again in a moment.', 'Não foi possível carregar a reciclagem. Tente novamente dentro de momentos.'], ['Try again', 'Tentar novamente']]],
  ['denied', () => ({...workspace(), listBin: async () => { throw new ObjectsApiError('denied'); }}), {}, [['Permission needed', 'Permissão necessária'], ['You do not have permission to open the recycle bin. Ask a workspace administrator to review your access.', 'Não tem permissão para abrir a reciclagem. Peça a um administrador do espaço de trabalho que reveja o seu acesso.']]],
  ['empty', () => workspace([]), {}, [['The recycle bin is empty', 'A reciclagem está vazia'], ['Deleted records stay here for 15 days, and can be restored until then.', 'Os registos eliminados ficam aqui durante 15 dias e podem ser restaurados até lá.']]],
  ['nothing found', () => workspace([]), {type: 'custom:project'}, [['Nothing found', 'Nada encontrado'], ['Clear search and filters', 'Limpar pesquisa e filtros']]],
  ['a type that is not there', () => ({...workspace(), listBin: async () => { throw new ObjectsApiError('missing', 'resource.unavailable'); }}), {type: 'custom:gone'}, [['Record type not available', 'Tipo de registo não disponível'], ['Clear search and filters', 'Limpar pesquisa e filtros']]],
  ['on a synced device', () => workspace(), {onDevice: true}, [['This is what this device holds, and it works offline. What you restore here goes to the server at the next sync.', 'Isto é o que este dispositivo guarda, e funciona sem ligação. O que restaurar aqui segue para o servidor na próxima sincronização.']]],
  ['with features that keep their own', () => workspace(), {ownPages: ['People', 'Organisations']}, [['Deleted records of People and Organisations are not listed here: restore each on its own page.', 'Os registos eliminados de People e Organisations não aparecem aqui: restaure cada um na sua própria página.']]],
  ['the list', () => workspace(), {}, [['Job · deleted by you', 'Job · eliminado por si'], ['Plan · deleted by Rui Leal', 'Plan · eliminado por Rui Leal'], ['and 3 linked records', 'e 3 registos ligados'], ['Kept until 8 January', 'Guardado até 8 de janeiro'], ['Restore', 'Restaurar'], ['Select', 'Selecionar']]],
];

describe('the states, in both languages at 390 points', () => {
  for (const [state, client, options, texts] of states) it(state, async () => {
    for (const [index, language] of ['en-GB', 'pt-PT'].entries()) for (const compact of [true, false]) {
      narrow = compact;
      await show(client(), {...options, language});
      const text = `${words()} ${[...container.querySelectorAll('[aria-label]')].map(nameOf).join(' ')}`;
      // The wide table has the same in columns.
      if (compact || state !== 'the list') for (const pair of texts) expect(text).toContain(pair[index]);
      if (index === 1) expect(text).not.toMatch(/\b(Restore|Deleted|deleted|Search|Select|Record type|Kept|Loading|Try again|Clear|Actions|Name|Sort|Me|Anyone)\b/);
      again();
    }
  });

  it('tries again after a failure', async () => {
    const client = workspace();
    client.listBin.mockRejectedValueOnce(new ObjectsApiError('unavailable'));
    await show(client);
    await press('Try again');
    expect(rowsShown()).toHaveLength(3);
  });

  it('restores several in Portuguese, saying what could not be and why', async () => {
    const reasons: [ObjectsApiError, string][] = [
      [new ObjectsApiError('conflict', 'records.duplicate_value'), 'outro registo usa agora um dos seus valores únicos'],
      [new ObjectsApiError('conflict', 'records.master_deleted'), 'Não foi possível restaurar Boiler cover porque algo a que pertence está eliminado ou indisponível.'],
      [new ObjectsApiError('conflict', 'records.version_conflict'), 'O registo Boiler cover não foi restaurado, porque mudou enquanto o via. Verifique-o e tente novamente.'],
      [new ObjectsApiError('denied'), 'Não tem permissão para restaurar Boiler cover.'],
      [new ObjectsApiError('missing'), 'Não foi possível restaurar Boiler cover: já não está na reciclagem, ou já não o pode ver.'],
      [new ObjectsApiError('unavailable'), 'Não foi possível restaurar Boiler cover. Tente novamente dentro de momentos.'],
    ];
    for (const [reason, text] of reasons) {
      await show(workspace(all, {b1: reason, a1: {restored: 2, skipped: 1}}), {language: 'pt-PT'});
      await press('Selecionar');
      await press('Selecionar todos os visíveis');
      expect(spoken()).toEqual(['3 selecionados']);
      await press('Restaurar 3');
      expect(words(container.querySelector('.bin-page__notice'))).toBe('2 restaurados, 1 não foi possível restaurar. Foram repostas 2 ligações. 1 ligação não foi reposta porque o registo que a tinha mudou ou está na reciclagem.');
      expect(words(rowOf('Boiler cover'))).toContain(text);
      again();
    }
  });
});
