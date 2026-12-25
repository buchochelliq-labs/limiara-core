// @vitest-environment happy-dom
import {readFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient} from './api';
import type {BinPage, BinQuery, BinRow} from './bin';
import {RecycleBinPage} from './RecycleBin';
import {createStay, type Stay} from './stay';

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

type Outcome = Error | {restored: number; skipped: number} | null;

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
      if (outcome instanceof Error) throw outcome;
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
type Options = {language?: string; type?: string; onDevice?: boolean; deviceOnly?: boolean; ownPages?: string[]; stay?: Stay};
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
    // A deleted record has no page to open, and only those who may are offered to delete for good.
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
      [new ObjectsApiError('unavailable'), 'No answer came for Boiler cover, and it is still in the recycle bin. It may be restored yet: check before you try again.'],
      [new ObjectsApiError('unavailable', 'server.failed'), 'Boiler cover could not be restored. Try again in a moment.'],
      [new TypeError('no network'), 'No answer came for Boiler cover, and it is still in the recycle bin. It may be restored yet: check before you try again.'],
    ] as const) for (const compact of [true, false]) {
      narrow = compact;
      const client = workspace(all, {b1: reason});
      await show(client);
      await press('Restore Boiler cover');
      expect(spoken()).toEqual([text]);
      expect((compact ? rowOf('Boiler cover') : rowOf('Boiler cover')?.nextElementSibling)?.querySelector('[role="alert"]')?.textContent).toBe(text);
      // Its reason is no part of the row's name.
      if (!compact) expect(words(rowOf('Boiler cover')?.querySelector('th'))).toBe('Boiler coverand 3 linked records');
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
      [new ObjectsApiError('unavailable', 'server.failed'), 'Não foi possível restaurar Boiler cover. Tente novamente dentro de momentos.'],
    ];
    for (const [reason, text] of reasons) {
      await show(workspace(all, {b1: reason, a1: {restored: 2, skipped: 1}}), {language: 'pt-PT'});
      await press('Selecionar');
      await press('Selecionar todos os visíveis');
      expect(spoken()).toEqual(['3 selecionados']);
      await press('Restaurar 3');
      expect(words(container.querySelector('.bin-page__notice'))).toBe(`${reason.reason === 'unavailable' ? '1 restaurado, e não foi possível restaurar 1. Interrompido, com 1 registo por restaurar.' : '2 restaurados, e não foi possível restaurar 1.'} Foram repostas 2 ligações. 1 ligação não foi reposta porque o registo que a tinha mudou ou está na reciclagem.`);
      expect(words(rowOf('Boiler cover'))).toContain(text);
      again();
    }
  });
});

/** A promise to open when the test says. */
function gate() {
  let open: () => void = () => undefined;
  const wait = new Promise<void>(resolve => { open = resolve; });
  return {wait, open: async () => { await act(async () => { open(); }); await settle(); }};
}
/** Holds each undelete until the gate opens. */
function held(client: ReturnType<typeof workspace>, from = 1) {
  const door = gate();
  const real = client.undeleteRecord.getMockImplementation()!;
  let calls = 0;
  client.undeleteRecord.mockImplementation(async (...sent) => { calls += 1; if (calls >= from) await door.wait; return real(...sent); });
  return door;
}
const typeInto = async (label: string, value: string) => act(async () => {
  const control = field(label)!;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(control, value);
  control.dispatchEvent(new Event('input', {bubbles: true}));
});
const rest = async (ms: number) => { await act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); }); await settle(); };
const notice = () => words(container.querySelector('.bin-page__notice'));
const many = (count: number) => Array.from({length: count}, (_, index) => row(`r${index}`, `Record ${index}`, 24));
const lost = new ObjectsApiError('unavailable');

describe('what overlaps a restore', () => {
  it('never shows a restored record again when Show more answers afterwards', async () => {
    const client = workspace(many(50));
    const door = gate();
    client.listBin.mockImplementation(async ({cursor}) => {
      if (!cursor) return {rows: [...client.state.held], nextCursor: 'next'};
      await door.wait;
      return {rows: [joao], nextCursor: null};
    });
    await show(client);
    await press('Show more');
    await press('Restore Record 0');
    await door.open();
    expect(rowOf('Record 0')).toBeUndefined();
    expect(rowsShown()).toHaveLength(49);
    // The page is asked for again, and joins the list as it is now.
    await press('Show more');
    expect(rowOf('Record 0')).toBeUndefined();
    expect(rowsShown()).toHaveLength(50);
  });

  it('never shows a restored record again when a running search answers afterwards, and finishes the search', async () => {
    const extra = row('e1', 'Extra', 22);
    const client = workspace([leak, extra, cover]);
    const door = gate();
    let first = true;
    client.listBin.mockImplementation(async ({cursor}) => {
      if (!cursor) return {rows: client.state.held.filter(item => item.id !== 'b1'), nextCursor: 'next'};
      if (first) { first = false; await door.wait; }
      return {rows: client.state.held.filter(item => item.id === 'b1'), nextCursor: null};
    });
    await show(client);
    await press('Restore Leak under the sink');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['e1', 'b1']);
    await door.open();
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['e1', 'b1']);
    expect(words()).not.toContain('Still searching');
  });

  it('reports the outcome and reads the current list again when the sort changed meanwhile', async () => {
    for (const refused of [true, false]) {
      const client = workspace([leak, {...cover, linked: 0}, joao], refused ? {b1: new ObjectsApiError('conflict', 'records.duplicate_value')} : {});
      const door = held(client);
      await show(client);
      await press('Restore Boiler cover');
      await press('Search and filters');
      await set('Sort', 'name');
      await door.open();
      const reads = client.listBin.mock.calls.length;
      expect(client.listBin.mock.calls[reads - 1]?.[0].sort).toBe('name');
      expect(spoken()).toContain(refused ? 'Boiler cover could not be restored because another record now uses one of its unique values.' : 'Boiler cover was restored.');
      expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(refused ? ['b1', 'c1', 'a1'] : ['c1', 'a1']);
      again();
    }
  });

  it('keeps the outcome when a filter no longer shows the record, or its list fails', async () => {
    for (const fails of [true, false]) {
      const client = workspace(all, {b1: new ObjectsApiError('conflict', 'records.duplicate_value')});
      const door = held(client);
      await show(client);
      await press('Restore Boiler cover');
      await press('Search and filters');
      await set('Deleted by', 'me');
      if (fails) client.listBin.mockRejectedValue(lost);
      await door.open();
      expect(rowOf('Boiler cover')).toBeUndefined();
      expect(spoken()).toContain('Boiler cover could not be restored because another record now uses one of its unique values.');
      expect(button('Try again') !== undefined).toBe(fails);
      expect(container.querySelector('[role="status"].ui-skeleton, .ui-skeleton')).toBeNull();
      again();
    }
  });

  it('keeps the outcome when a search typed meanwhile starts after it', async () => {
    narrow = false;
    const client = workspace();
    const door = held(client);
    await show(client);
    await press('Restore Leak under the sink');
    await typeInto('Search by name', 'boiler');
    await door.open();
    await rest(350);
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1']);
    expect(notice()).toBe('Leak under the sink was restored.');
  });

  it('leaves the focus where the member moved it', async () => {
    narrow = false;
    const client = workspace();
    const door = held(client);
    await show(client);
    await press('Restore Leak under the sink');
    field('Search by name')?.focus();
    await door.open();
    expect(rowOf('Leak')).toBeUndefined();
    expect(document.activeElement).toBe(field('Search by name'));
  });

  it('leaves the focus where the member moved it while more rows load', async () => {
    narrow = false;
    const client = workspace(many(50));
    const door = gate();
    client.listBin.mockImplementation(async ({cursor}) => { if (cursor) await door.wait; return cursor ? {rows: [joao], nextCursor: null} : {rows: client.state.held, nextCursor: 'next'}; });
    await show(client);
    await press('Show more');
    field('Search by name')?.focus();
    await door.open();
    expect(rowsShown()).toHaveLength(51);
    expect(document.activeElement).toBe(field('Search by name'));
  });

  it('ignores ticks, and says which record it is at', async () => {
    const client = workspace();
    const door = held(client, 2);
    await show(client);
    await press('Select');
    await tick('Leak');
    await tick('João');
    await press('Restore 2');
    expect(words(container.querySelector('.bin-page__running p'))).toBe('Restoring 2 of 2');
    await tick('Boiler cover');
    expect(box('Boiler cover')?.checked).toBe(false);
    expect(button('Restore 2')?.getAttribute('aria-busy')).toBe('true');
    await door.open();
    expect(notice()).toBe('2 records were restored.');
  });

  it('stops when asked, and keeps the rest selected', async () => {
    const client = workspace();
    const door = held(client, 2);
    await show(client);
    await press('Select');
    await press('Select all shown');
    await press('Restore 3');
    // Cancel keeps its place, and does nothing; a second tap on Stop finds the outcome there, not Cancel.
    await press('Cancel');
    expect(button('Restore 3')).toBeDefined();
    const [at] = [...container.querySelector('.bin-page')!.children].filter(item => item.contains(button('Stop')!));
    expect(at?.contains(button('Cancel')!)).toBe(false);
    expect(at?.nextElementSibling?.className).toBe('bin-page__notice');
    await press('Stop');
    expect(button('Stopping…')).toBeDefined();
    await door.open();
    expect(client.undeleteRecord).toHaveBeenCalledTimes(2);
    expect(notice()).toBe('2 records were restored. Stopped, with 1 record left to restore.');
    expect(box('João')?.checked).toBe(true);
    expect(button('Cancel')).toBeDefined();
  });

  it('stops at once when the member is signed out, and says so', async () => {
    const client = workspace(many(50));
    const real = client.undeleteRecord.getMockImplementation()!;
    client.undeleteRecord.mockImplementation(async (object, id, version) => { if (id === 'r2') throw new ObjectsApiError('unavailable', 'auth.unauthenticated'); return real(object, id, version); });
    await show(client);
    await press('Select');
    await press('Select all shown');
    await press('Restore 50');
    expect(client.undeleteRecord).toHaveBeenCalledTimes(3);
    expect(notice()).toBe('2 records were restored. You are signed out, so 48 records were not restored. Sign in, then try again.');
    expect(container.querySelector('.bin-row__problem')).toBeNull();
    expect(rowsShown().filter(item => item.querySelector('input')?.checked)).toHaveLength(48);
  });

  it('finishes what was asked for after the page is left, and shows it done when the member is back', async () => {
    const client = workspace();
    const stay = createStay();
    const door = held(client);
    await show(client, {stay});
    await press('Select');
    await press('Select all shown');
    await press('Restore 3');
    again();
    await show(client, {stay});
    expect(rowsShown()).toHaveLength(3);
    await door.open();
    expect(client.undeleteRecord).toHaveBeenCalledTimes(3);
    expect(words()).toContain('The recycle bin is empty');
  });

  it('stops once the workspace is left', async () => {
    const client = workspace();
    const stay = createStay();
    const door = held(client);
    await show(client, {stay});
    await press('Select');
    await press('Select all shown');
    await press('Restore 3');
    again();
    stay.end();
    await door.open();
    expect(client.undeleteRecord).toHaveBeenCalledTimes(1);
  });
});

describe('an answer that never came', () => {
  it('says the record may have been restored once it is no longer in the bin', async () => {
    const client = workspace();
    client.undeleteRecord.mockImplementation(async (_object, id) => { client.state.held = client.state.held.filter(item => item.id !== id); throw lost; });
    await show(client);
    await press('Restore Boiler cover');
    expect(rowOf('Boiler cover')).toBeUndefined();
    expect(spoken()).toEqual(['Boiler cover is no longer in the recycle bin, and may have been restored.']);
    await press('Select');
    await press('Select all shown');
    await press('Restore 2');
    expect(notice()).toBe('Leak under the sink is no longer in the recycle bin, and may have been restored. Stopped, with 1 record left to restore.');
    expect(box('João')?.checked).toBe(true);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it('looks for a record that the list read again does not reach', async () => {
    for (const there of [true, false]) {
      const client = workspace(many(51));
      client.listBin.mockImplementation(async ({search}) => search ? {rows: there ? client.state.held.filter(item => item.name === search) : [], nextCursor: null} : {rows: client.state.held.filter(item => item.id !== 'r3' || client.undeleteRecord.mock.calls.length === 0).slice(0, 50), nextCursor: 'next'});
      client.undeleteRecord.mockRejectedValue(lost);
      await show(client);
      await press('Restore Record 3');
      expect(client.listBin).toHaveBeenLastCalledWith(expect.objectContaining({type: 'custom:job', search: 'Record 3'}), expect.anything());
      expect(spoken()).toEqual([there ? 'No answer came for Record 3, and it is still in the recycle bin. It may be restored yet: check before you try again.' : 'Record 3 is no longer in the recycle bin, and may have been restored.']);
      again();
    }
  });

  it('says it does not know when the list cannot be read either', async () => {
    const client = workspace(all, {a1: lost});
    await show(client);
    client.listBin.mockRejectedValue(lost);
    await press('Restore Leak under the sink');
    expect(spoken()).toEqual(['No answer came for Leak under the sink, so it may have been restored. Check before you try again.']);
    expect(rowsShown()).toHaveLength(3);
    // With no answer for the list there is none for one record of it.
    expect(client.listBin).toHaveBeenCalledTimes(2);
    await press('Select');
    await tick('Leak');
    await press('Restore 1');
    expect(notice()).toBe('No answer came for 1 record, so it may have been restored.');
    expect(notice()).not.toContain('could not be');
  });

  it('keeps a restore that worked when only the list cannot be read again', async () => {
    const client = workspace(all, {b1: new ObjectsApiError('denied')});
    await show(client);
    await press('Select');
    await press('Select all shown');
    client.listBin.mockRejectedValue(lost);
    await press('Restore 3');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1']);
    expect(notice()).toBe('2 restored, 1 could not be.');
  });
});

describe('reading no more than needed', () => {
  it('does not read the list again after a restore that can change nothing else in it', async () => {
    const client = workspace();
    await show(client);
    await press('Restore Leak under the sink');
    expect(client.listBin).toHaveBeenCalledTimes(1);
    // One with linked records, or a list with a record that waits for another, can change.
    await press('Restore Boiler cover');
    expect(client.listBin).toHaveBeenCalledTimes(2);
  });

  it('offers a record by itself once what it belongs to is back', async () => {
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    await show(workspace([{...cover, linked: 0}, visit]));
    await press('Restore Boiler cover');
    expect(button('Restore January')).toBeDefined();
  });

  it('reads again the types after a restore', async () => {
    const client = workspace();
    await show(client);
    await press('Search and filters');
    await press('Restore Boiler cover');
    expect([...field('Record type')?.querySelectorAll('option') ?? []].map(words)).toEqual(['Every type', 'Job', 'Customer']);
  });

  it('reads on when every row shown was restored', async () => {
    const client = workspace([leak]);
    client.listBin.mockImplementation(async () => client.state.held.length > 0 ? {rows: many(49).concat(client.state.held), nextCursor: 'next'} : {rows: [joao], nextCursor: null});
    client.undeleteRecord.mockImplementation(async () => { client.state.held = []; return {lookupsRestored: null} as Awaited<ReturnType<ObjectsClient['undeleteRecord']>>; });
    await show(client);
    await press('Select');
    await press('Select all shown');
    await press('Restore 50');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['c1']);
  });

  it('waits for the typing to rest, and searches at once on Enter', async () => {
    narrow = false;
    const client = workspace();
    await show(client);
    await typeInto('Search by name', 'b');
    await rest(60);
    await typeInto('Search by name', 'bo');
    await rest(60);
    expect(client.listBin).toHaveBeenCalledTimes(1);
    await rest(320);
    expect(client.listBin.mock.calls.map(([query]) => query.search)).toEqual([undefined, 'bo']);
    await typeInto('Search by name', 'jo');
    await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
    await settle();
    expect(client.listBin.mock.calls.at(-1)?.[0].search).toBe('jo');
  });

  it('asks for more once for two taps, and says when it fails', async () => {
    const client = workspace(many(50));
    const door = gate();
    let fail = true;
    client.listBin.mockImplementation(async ({cursor}) => { if (!cursor) return {rows: client.state.held, nextCursor: 'next'}; await door.wait; if (fail) throw lost; return {rows: [joao], nextCursor: null}; });
    await show(client);
    await act(async () => { button('Show more')?.click(); button('Show more')?.click(); });
    await press('Show more');
    expect(client.listBin).toHaveBeenCalledTimes(2);
    await door.open();
    expect(spoken()).toEqual(['The recycle bin could not be loaded. Try again in a moment.']);
    expect(rowsShown()).toHaveLength(50);
    fail = false;
    await press('Show more');
    expect(rowsShown()).toHaveLength(51);
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it('gives up its reads when the page is left or the list changes, and takes no late answer', async () => {
    const client = workspace();
    const door = gate();
    const signals: (AbortSignal | undefined)[] = [];
    client.listBin.mockImplementation((async ({sort}: BinQuery, signal?: AbortSignal) => { signals.push(signal); if (sort === 'name') return {rows: [cover], nextCursor: null}; await door.wait; return {rows: all, nextCursor: 'next'}; }) as typeof client.listBin);
    await show(client);
    await press('Search and filters');
    await set('Sort', 'name');
    expect(signals.map(signal => signal?.aborted)).toEqual([true, false]);
    await door.open();
    expect(rowsShown()).toHaveLength(1);
    again();
    expect(signals.map(signal => signal?.aborted)).toEqual([true, true]);
  });
});

describe('selecting and the search', () => {
  it('searches first when a search was waiting, and keeps the selection made after', async () => {
    narrow = false;
    const client = workspace();
    await show(client);
    await typeInto('Search by name', 'e');
    await press('Select');
    expect(client.listBin.mock.calls.at(-1)?.[0].search).toBe('e');
    await tick('Leak');
    await rest(350);
    expect(box('Leak')?.checked).toBe(true);
    expect(button('Cancel')).toBeDefined();
  });

  it('drops the selection when the list becomes another', async () => {
    const client = workspace();
    let go: (route: string) => void = () => undefined;
    function Address() { const [type, setType] = useState<string>(); go = route => setType(route); return <RecycleBinPage client={client} memberId={ME} type={type} onNavigate={() => undefined} />; }
    await act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><Address /></LanguageProvider>); });
    await settle();
    await press('Select');
    await tick('Boiler cover');
    await act(async () => { go('custom:plan'); });
    await settle();
    expect(container.querySelector('input[type="checkbox"]')).toBeNull();
    expect(button('Restore Boiler cover')).toBeDefined();
    // Not kept out of sight either.
    await press('Select');
    expect(box('Boiler cover')?.checked).toBe(false);
    expect(words(container.querySelector('.page-header p'))).toBe('None selected');
  });

  it('gives a master shown its place by when it was deleted', async () => {
    // The master was deleted after João, so it is restored before him.
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'b1', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    const client = workspace([leak, cover, joao, visit]);
    await show(client);
    await press('Select');
    await tick('Leak');
    await tick('João');
    await tick('January');
    await press('Restore 4');
    expect(client.undeleteRecord.mock.calls.map(call => call[1])).toEqual(['a1', 'b1', 'c1', 'v1']);
  });

  it('counts one record once when what it belongs to is refused', async () => {
    const visit = row('v1', 'January', 20, {canRestore: false, belongsTo: {id: 'zz', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 2}});
    await show(workspace([visit], {zz: new ObjectsApiError('denied'), v1: new ObjectsApiError('conflict', 'records.master_deleted')}));
    await press('Select');
    await tick('January');
    await press('Restore 2');
    expect(notice()).toBe('None restored, 1 could not be.');
  });
});

describe('what a row and a message say', () => {
  it('offers nothing on a record deleted with one the member cannot see', async () => {
    await show(workspace([row('v1', 'January', 20, {object: 'custom:visit', label: 'Visit', canRestore: false, belongsTo: 'unnamed'}), leak]));
    expect(lines('January')).toEqual(['January', 'Visit · deleted by you', 'Cannot be restored now: something it belongs to is deleted or unavailable.', 'Kept until 4 January']);
    expect(rowOf('January')?.querySelector('button')).toBeNull();
    await press('Select');
    expect(box('January')).toBeNull();
  });

  it('gives a name nobody can see a name', async () => {
    for (const name of ['\u200b', ' \u2060', '\u3164']) {
      const client = workspace([row('z', name, 24)]);
      await show(client);
      expect(lines('Untitled record')[0]).toBe('Untitled record');
      await press('Restore Untitled record');
      expect(notice()).toBe('Untitled record was restored.');
      again();
    }
  });

  it('says that a record archived before comes back archived', async () => {
    const client = workspace();
    const real = client.undeleteRecord.getMockImplementation()!;
    client.undeleteRecord.mockImplementation(async (object, id, version) => ({...await real(object, id, version), archivedAt: id === 'c1' ? null : '2026-12-01T09:00:00Z'}));
    await show(client);
    await press('Restore Leak under the sink');
    expect(notice()).toBe('Leak under the sink was restored. It is still archived, so it shows only among archived records.');
    await press('Select');
    await press('Select all shown');
    await press('Restore 2');
    expect(notice()).toBe('2 records were restored. 1 of them is still archived, and shows only among archived records.');
  });

  it('promises no 15 days in a workspace kept only on this device', async () => {
    for (const [language, intro, empty] of [
      ['en-GB', 'Everything deleted in this workspace that you can see. Each record shows the day it is kept until, once it has one.', 'Deleted records stay here, and each shows the day it is kept until, once it has one.'],
      ['pt-PT', 'Tudo o que foi eliminado neste espaço de trabalho e que pode ver. Cada registo indica até que dia fica guardado, quando esse dia já estiver definido.', 'Os registos eliminados ficam aqui, e cada um indica até que dia fica guardado, quando esse dia já estiver definido.'],
    ] as const) {
      await show(workspace([row('a', 'One', 24, {keptUntil: null, keptReason: 'no_removal_date'})]), {language, deviceOnly: true});
      expect(words(container.querySelector('.page-header p'))).toBe(intro);
      again();
      await show(workspace([]), {language, deviceOnly: true});
      expect(words()).toContain(empty);
      expect(words()).not.toMatch(/15/);
      again();
    }
  });

  it('keeps the message region in place while it is empty, so its first message is heard', () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'objects.css'), 'utf8');
    const rules = [...css.matchAll(/([^{}]*bin-page__notice[^{}]*)\{([^}]*)\}/g)].map(match => match[2]);
    expect(rules.length).toBeGreaterThan(0);
    for (const rule of rules) expect(rule).not.toMatch(/display:\s*none|visibility:\s*hidden/);
  });

  it('leaves room for large text: the page is no wider than the screen, and the button goes under the words', () => {
    const here = dirname(fileURLToPath(import.meta.url));
    // A least width in rem doubles with the text, and pushes the end of every row off a phone's screen.
    expect(readFileSync(join(here, '../styles/global.css'), 'utf8')).toMatch(/body \{[^}]*min-width: 320px/);
    expect(readFileSync(join(here, 'objects.css'), 'utf8')).toMatch(/\.bin-row__body \{[^}]*flex-wrap: wrap/);
  });
});

describe('coming back to a restore', () => {
  /** Leaves the page and opens it again, in the same workspace. */
  const back = async (client: ObjectsClient, stay: Stay) => { again(); await show(client, {stay}); };

  it('is busy until it ends, says how far it is, and lets it be stopped', async () => {
    const client = workspace(many(5));
    const stay = createStay();
    const door = held(client, 2);
    await show(client, {stay});
    await press('Select');
    await press('Select all shown');
    await press('Restore 5');
    await back(client, stay);
    expect(words(container.querySelector('.bin-page__running p'))).toBe('A restore you started is still running. Restoring 2 of 5');
    expect(button('Restore Record 4')?.getAttribute('aria-disabled')).toBe('true');
    await press('Restore Record 4');
    await press('Select');
    expect(client.undeleteRecord).toHaveBeenCalledTimes(2);
    expect(button('Restore Record 4')).toBeDefined();
    await press('Stop');
    await door.open();
    expect(client.undeleteRecord).toHaveBeenCalledTimes(2);
    expect(notice()).toBe('2 records were restored. Stopped, with 3 records left to restore.');
    expect(container.querySelector('.bin-page__running')).toBeNull();
    expect(rowsShown()).toHaveLength(3);
    // The next one is restored as ever, and nothing comes back.
    await press('Cancel');
    await press('Restore Record 4');
    expect(rowsShown()).toHaveLength(2);
    expect(client.state.held).toHaveLength(2);
  });

  it('reads no more rows until it ends, whose list would show what it restores', async () => {
    const client = workspace(many(50));
    client.listBin.mockImplementation(async ({cursor}) => cursor ? {rows: [joao], nextCursor: null} : {rows: client.state.held, nextCursor: 'next'});
    const stay = createStay();
    const door = held(client);
    await show(client, {stay});
    await press('Restore Record 0');
    await back(client, stay);
    await press('Show more');
    expect(rowsShown()).toHaveLength(50);
    await door.open();
    // The list is filled up again from the next page.
    expect(rowOf('Record 0')).toBeUndefined();
    expect(rowsShown()).toHaveLength(50);
    expect(notice()).toBe('Record 0 was restored.');
  });

  it('tells what failed while the member was away, once, and again if the page is drawn anew', async () => {
    const client = workspace(all, {b1: new ObjectsApiError('conflict', 'records.duplicate_value')});
    const stay = createStay();
    const door = held(client);
    await show(client, {stay});
    await press('Restore Boiler cover');
    again();
    await door.open();
    const why = 'Boiler cover could not be restored because another record now uses one of its unique values.';
    await show(client, {stay});
    expect(spoken()).toContain(why);
    expect(rowsShown()).toHaveLength(3);
    await back(client, stay);
    expect(words(rowOf('Boiler cover'))).toContain(why);
    // Turning to something else puts it away.
    await press('Select');
    await back(client, stay);
    expect(words()).not.toContain('could not be restored');
  });

  it('does not take the search from a member who is using it when the restore ends', async () => {
    narrow = false;
    for (const doing of ['typing', 'in a filter']) {
      const client = workspace(all, {b1: new ObjectsApiError('denied')});
      const stay = createStay();
      const door = held(client);
      await show(client, {stay});
      await press('Select');
      await press('Select all shown');
      await press('Restore 3');
      await back(client, stay);
      const control = field(doing === 'typing' ? 'Search by name' : 'Sort')!;
      if (doing === 'typing') await typeInto('Search by name', 'boiler');
      else control.focus();
      await door.open();
      const told = () => {
        expect(notice()).toBe('2 restored, 1 could not be.');
        expect(words()).toContain('You do not have permission to restore Boiler cover.');
        expect(box('Boiler cover')).toBeNull();
        expect(field('Search by name')?.closest('form')?.hidden).toBe(false);
      };
      told();
      if (doing === 'typing') await rest(350);
      else expect(document.activeElement).toBe(control);
      told();
      again();
    }
  });

  it('tells what came of several, and keeps what is left selected', async () => {
    const client = workspace(all, {b1: new ObjectsApiError('denied')});
    const stay = createStay();
    const door = held(client);
    await show(client, {stay});
    await press('Select');
    await press('Select all shown');
    await press('Restore 3');
    again();
    await door.open();
    await show(client, {stay});
    expect(notice()).toBe('2 restored, 1 could not be.');
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(['b1']);
    expect(box('Boiler cover')?.checked).toBe(true);
  });
});

describe('an answer that is late', () => {
  it('waits no longer than half a minute for one, also after Stop', async () => {
    const client = workspace();
    client.undeleteRecord.mockImplementation(() => new Promise(() => undefined));
    await show(client);
    await press('Select');
    await press('Select all shown');
    vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
    try {
      const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
      await act(async () => { button('Restore 3')?.click(); });
      await act(async () => { button('Stop')?.click(); });
      await wait(29_000);
      expect(button('Stopping…')).toBeDefined();
      await wait(2_000);
    } finally { vi.useRealTimers(); }
    await settle();
    expect(client.undeleteRecord).toHaveBeenCalledTimes(1);
    expect(notice()).toBe('No answer came for 1 record, still in the recycle bin. It may be restored yet. Stopped, with 2 records left to restore.');
    expect(button('Stopping…')).toBeUndefined();
  });

  it('does not wait for ever for the list either', async () => {
    const client = workspace(all, {b1: lost});
    await show(client);
    client.listBin.mockImplementation(() => new Promise(() => undefined));
    vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
    try {
      await act(async () => { button('Restore Boiler cover')?.click(); });
      await act(async () => { await vi.advanceTimersByTimeAsync(31_000); });
    } finally { vi.useRealTimers(); }
    await settle();
    expect(spoken()).toEqual(['No answer came for Boiler cover, so it may have been restored. Check before you try again.']);
    expect(button('Restore Boiler cover')?.getAttribute('aria-disabled')).toBeNull();
  });

  it('knows a record that the server restored after all', async () => {
    for (const language of ['en-GB', 'pt-PT']) {
      const client = workspace();
      client.undeleteRecord.mockImplementationOnce(async () => { throw lost; });
      await show(client, {language});
      const name = language === 'pt-PT' ? 'Restaurar Boiler cover' : 'Restore Boiler cover';
      await press(name);
      expect(spoken()).toEqual([language === 'pt-PT' ? 'Não houve resposta sobre Boiler cover, que continua na reciclagem. Ainda pode vir a ser restaurado: verifique antes de tentar novamente.' : 'No answer came for Boiler cover, and it is still in the recycle bin. It may be restored yet: check before you try again.']);
      client.state.held = client.state.held.filter(item => item.id !== 'b1');
      await press(name);
      expect(spoken()).toEqual([language === 'pt-PT' ? 'O registo Boiler cover já não está na reciclagem e pode ter sido restaurado.' : 'Boiler cover is no longer in the recycle bin, and may have been restored.']);
      again();
    }
  });

  it('leaves the list the member asked for while the last one was read again', async () => {
    const client = workspace(all, {b1: lost});
    await show(client);
    await press('Search and filters');
    const real = client.listBin.getMockImplementation()!;
    const list = gate();
    const lookup = gate();
    client.listBin.mockImplementation(async query => { const page = await real(query); if (query.search) await lookup.wait; else if (query.sort !== 'name') await list.wait; return page; });
    await press('Restore Boiler cover');
    await set('Sort', 'name');
    const order = ['b1', 'c1', 'a1'];
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(order);
    await list.open();
    await lookup.open();
    expect(rowsShown().map(item => item.getAttribute('data-bin-row'))).toEqual(order);
    expect(words(rowOf('Boiler cover'))).toContain('No answer came for Boiler cover, and it is still in the recycle bin.');
  });
});
