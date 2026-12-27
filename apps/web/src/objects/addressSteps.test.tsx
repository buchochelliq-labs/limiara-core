// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {AddressFinder, AddressLookupContext} from '../workspace/AddressFinder';
import {AddressLookupError, createAddressLookupClient, placeRowsFrom, type AddressLookupState, type AddressSuggestion, type FoundAddress, type FoundPlace, type PlaceQuestion, type PlaceRow, type PlaceRows} from '../workspace/addressLookup';
import {isListedPostcode, listedStreet} from '../workspace/houseNumber';
import {withFoundAddress} from './foundAddress';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

/** A made-up country's list: Oldport with two areas, Elm around it, and Little with one area. */
const lists = {steps: ['town' as const, 'area' as const, 'street' as const], credit: 'Example Survey', statements: ['Contains example data.'], licence: 'Example Licence', minChars: 2};
const maps: AddressLookupState = {available: true, on: true, provider: 'Example Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 200, minChars: 3, lists};
const none: AddressLookupState = {...maps, available: false, on: false, provider: null};
const place = (title: string, step: 'area' | 'street', line = '', more: Partial<PlaceRow> = {}): PlaceRow => ({title, other: '', line, near: false, around: false, ...more, leads: {id: title, step}, place: null});
const road = (title: string, line = '', district = 'OP1', shared = false, near = false): PlaceRow => ({title, other: '', line, near, around: false, leads: null, place: {street: title, locality: 'Oldport', country: 'GB', district, shared}});
const towns = [place('Oldport', 'area', 'Greater Oldport', {other: 'Hen Borth'}), place('Elm', 'area', 'Oldport', {around: true}), place('Little', 'street', 'Elsewhere')];
const areas = [place('Beach', 'street'), place('North End', 'street')];
const beach = [road('Mill Lane'), road('Far Lane', 'Beach', 'OP2', false, true)];
const all = [road('Church Road', 'Beach, OP1', 'OP1', true), road('Church Road', 'North End, OP2', 'OP2', true), ...Array.from({length: 118}, (_, n) => road(`Road ${n}`, 'North End'))];

let container: HTMLDivElement;
let root: Root;
let state: AddressLookupState;
let questions: PlaceQuestion[];
let suggested: string[];
let filled: FoundAddress[];
let list: (question: PlaceQuestion) => PlaceRows | Error;
let suggest: (text: string) => AddressSuggestion[];
let found: (text: string) => FoundPlace | null;

const fits = (rows: PlaceRow[], text: string) => rows.filter(row => `${row.title} ${row.line}`.toLowerCase().includes(text.toLowerCase()));
const client = {
  state: async () => state,
  suggest: async (text: string) => { suggested.push(text); return suggest(text); },
  place: async (text: string) => found(text),
  list: async (question: PlaceQuestion) => { questions.push(question); const answer = list(question); if (answer instanceof Error) throw answer; return answer; },
};
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
const box = () => container.querySelector('input') as HTMLInputElement;
const label = () => plain(container.querySelector(`label[for="${CSS.escape(box().id)}"]`)?.textContent);
const type = async (value: string) => {
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box()), 'value')?.set;
  await act(async () => { setter?.call(box(), value); box().dispatchEvent(new Event('input', {bubbles: true})); });
  await wait(130);
};
const button = (name: string) => [...container.querySelectorAll('button')].find(item => plain(item.textContent) === name);
const click = async (name: string) => { const it = button(name); if (!it) throw new Error(`no button ${name} in ${plain(container.textContent)}`); await act(async () => { it.focus(); it.click(); }); await wait(10); };
const rows = () => [...container.querySelectorAll('.address-finder__suggestion')].map(item => plain(item.textContent));
const trail = () => [...container.querySelectorAll('.address-finder__trail li')].map(item => plain(item.textContent));
const status = () => plain(container.querySelector('[role="status"]')?.textContent);
const connected = (value: boolean) => act(async () => { Object.defineProperty(navigator, 'onLine', {configurable: true, value}); window.dispatchEvent(new Event(value ? 'online' : 'offline')); });

function Box() {
  const [draft, setDraft] = useState<unknown>();
  return <AddressFinder address={draft} onFound={(address, since) => { filled.push(address); setDraft(withFoundAddress(draft, address, since)); }} />;
}
const show = async () => {
  await act(async () => { root.render(<AddressLookupContext.Provider value={{client}}><Box /></AddressLookupContext.Provider>); });
  await wait(0);
};

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  [state, questions, suggested, filled] = [maps, [], [], []];
  list = ({step, under, text, skip}) => {
    const from = step === 'town' ? towns : step === 'area' ? areas : under === 'Beach' ? beach : all;
    const rows = fits(from, text);
    return {rows: rows.slice(skip, skip + 50), total: rows.length};
  };
  suggest = text => /\d/.test(text) ? [{title: '84 Mill Lane', subtitle: 'Oldport, OP1 4NZ'}] : [{title: 'Harbour Quarter', subtitle: 'Oldport'}];
  found = () => ({line1: '84 Mill Lane', street: 'Mill Lane', number: '84', postcode: 'OP1 4NZ', locality: 'Old Port', region: 'Shire', country: 'GB'});
});
afterEach(async () => { await connected(true); await act(async () => root.unmount()); container.remove(); });

describe('finding an address step by step', () => {
  it('goes from a town to its area and street, sending nothing, and asks the maps for the postcode only', async () => {
    await show();
    await type('oldport');
    await wait(300);
    // The first box says where each town is and what comes next; both names of a place with two are there.
    expect(rows()).toEqual(['Oldport (Hen Borth)Greater Oldport · choose an area', 'ElmOldport · choose an area', 'Search the maps for “oldport”Sends it to Example Maps']);
    expect(plain(container.querySelector('.address-finder__source')?.textContent)).toBe('Places: Example Survey');
    expect(status()).toContain('2 places to choose from.');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    expect([trail(), label()]).toEqual([['Search', 'Oldport'], 'Area in Oldport']);
    expect(document.activeElement?.getAttribute('aria-current')).toBe('step');
    expect(rows()).toEqual(['All of OldportIf you are not sure of the area', 'Beach', 'North End']);
    await click('Beach');
    expect([trail(), label()]).toEqual([['Search', 'Oldport', 'Beach'], 'Street in Beach']);
    expect(rows()).toEqual(['Mill Lane', 'Far LaneNear Beach']);
    await click('Mill Lane');
    // The street is in the address at once, and so far nothing was sent.
    expect(filled.at(-1)).toEqual({line1: 'Mill Lane', postcode: '', locality: 'Oldport', region: '', country: 'GB'});
    expect([suggested, label(), document.activeElement]).toEqual([[], 'House number or name', box()]);
    expect(plain(container.textContent)).toContain('Check the number with the customer.');
    await type('84');
    await wait(250);
    expect(suggested).toEqual(['84 Mill Lane, Oldport']);
    expect(plain(container.querySelector('.address-finder__source')?.textContent)).toBe('Postcode from Example Maps');
    await click('84 Mill LaneOldport, OP1 4NZ');
    // The maps' own town and region are left aside.
    expect(filled.at(-1)).toEqual({line1: '84 Mill Lane', postcode: 'OP1 4NZ', locality: 'Oldport', region: '', country: 'GB'});
    expect(status()).toBe('Filled in, with the postcode from Example Maps. Check it before you go on.');
    expect([trail(), label()]).toEqual([[], 'Find the address']);
  });

  it('leaves the postcode empty when the maps’ answer cannot be that street’s', async () => {
    const mill = listedStreet({street: 'Mill Lane', locality: 'Oldport', country: 'GB', district: 'OP1', shared: false});
    const answer = found('') as FoundPlace;
    expect(isListedPostcode(answer, mill)).toBe(true);
    expect(isListedPostcode({...answer, street: 'Mill Ln'}, mill)).toBe(true);
    for (const wrong of [{postcode: ''}, {postcode: 'OP11 4NZ'}, {postcode: 'XX1 4NZ'}, {street: 'Old Mill Lane'}, {street: ''}]) expect(isListedPostcode({...answer, ...wrong}, mill)).toBe(false);
    found = () => ({...answer, postcode: 'OP2 9ZZ'});
    await show();
    await type('old');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    await click('Beach');
    await click('Mill Lane');
    await type('84');
    await wait(250);
    await click('84 Mill LaneOldport, OP1 4NZ');
    expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: ''});
    expect(status()).toContain('add the postcode');
  });

  it('asks with the district only where the town has two streets of the name, and takes a house’s name', async () => {
    await show();
    await type('old');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    await click('All of OldportIf you are not sure of the area');
    expect(trail()).toEqual(['Search', 'Oldport', 'All of Oldport']);
    await click('Church RoadNorth End, OP2');
    await type('84');
    await wait(250);
    expect(suggested).toEqual(['84 Church Road, Oldport OP2']);
    // A name has no number to ask for.
    await type('Rose Cottage');
    await wait(250);
    await click('Use Rose Cottage as typed');
    expect(suggested).toHaveLength(1);
    expect(filled.at(-1)).toMatchObject({line1: 'Rose Cottage, Church Road', postcode: ''});
  });

  it('goes back by the places picked, and by Change to the same list', async () => {
    await show();
    await type('oldport');
    // Elm was found by where it is, so what was typed is before it.
    await click('ElmOldport · choose an area');
    expect(trail()).toEqual(['oldport', 'Elm']);
    await click('Beach');
    await click('Mill Lane');
    expect(trail()).toEqual(['oldport', 'Elm', 'Beach']);
    await click('Change');
    expect(rows()).toEqual(['Mill Lane', 'Far LaneNear Beach']);
    await click('Mill Lane');
    await click('Elm');
    expect(label()).toBe('Area in Elm');
    await click('oldport');
    expect([label(), box().value, document.activeElement]).toEqual(['Find the address', 'oldport', box()]);
    expect(trail()).toEqual([]);
  });

  it('goes from a town with one area straight to its streets', async () => {
    await show();
    await type('little');
    await click('LittleElsewhere · choose a street');
    expect(label()).toBe('Street in Little');
    expect(button('Not here? Search all of Little')).toBeUndefined();
  });

  it('shows a long list a page at a time, with the focus on the first new row', async () => {
    await show();
    await type('little');
    await click('LittleElsewhere · choose a street');
    expect(rows()).toHaveLength(50);
    await click('Show more (50 of 120)');
    expect(rows()).toHaveLength(100);
    expect(document.activeElement?.textContent).toBe('Road 48North End');
    await click('Show more (100 of 120)');
    expect(rows()).toHaveLength(120);
    expect(container.textContent).not.toContain('Show more');
    // Every page was of the same question.
    expect(questions.slice(-3).map(({skip}) => skip)).toEqual([0, 50, 100]);
  });

  it('searches all of the town, and then the maps, for a street the area does not have', async () => {
    await show();
    await type('old');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    await click('Beach');
    await type('Harbour Quarter');
    expect(status()).toBe('“Harbour Quarter” is not in the list.');
    expect(rows()).toEqual(['Search the maps for “Harbour Quarter” in OldportSends it to Example Maps']);
    await wait(250);
    expect(suggested).toEqual([]);
    await click('Not here? Search all of Oldport');
    expect([trail(), box().value]).toEqual([['Search', 'Oldport', 'All of Oldport'], 'Harbour Quarter']);
    await wait(130);
    await click('Search the maps for “Harbour Quarter” in OldportSends it to Example Maps');
    await wait(250);
    expect(suggested).toEqual(['Harbour Quarter, Oldport']);
    // The maps know a part of the town and no street: on to the town's streets.
    found = () => ({line1: 'Oldport', street: '', number: '', postcode: '', locality: 'Oldport', region: '', country: 'GB'});
    await click('Harbour QuarterOldport');
    expect([trail(), label(), box().value]).toEqual([['Search', 'Oldport', 'All of Oldport'], 'Street in Oldport', '']);
    expect(filled).toEqual([]);
  });

  it('asks the maps at once for what is not a town, and goes on from their answer', async () => {
    suggest = () => [{title: 'OP1 4HY', subtitle: 'Oldport'}];
    found = () => ({line1: 'Harbour Street', street: 'Harbour Street', number: '', postcode: 'OP1 4HY', locality: 'Oldport', region: '', country: 'GB'});
    await show();
    await type('op1 4hy');
    await wait(250);
    expect([suggested, rows()]).toEqual([['op1 4hy'], ['OP1 4HYOldport']]);
    await click('OP1 4HYOldport');
    // A street found by its postcode keeps it with a number.
    await type('12');
    expect(filled.at(-1)).toMatchObject({line1: '12 Harbour Street', postcode: 'OP1 4HY'});
    expect(status()).not.toContain('may differ');
    await click('Change');
    // A town the maps name goes on in the list.
    found = () => ({line1: '', street: '', number: '', postcode: '', locality: 'Oldport', region: '', country: 'GB'});
    await click('OP1 4HYOldport');
    await wait(10);
    expect([trail(), label()]).toEqual([['Search', 'Oldport'], 'Area in Oldport']);
  });

  it('works with the maps turned off and with no maps, and asks them nothing', async () => {
    for (const off of [{...maps, on: false}, none]) {
      state = off;
      await act(async () => root.unmount());
      root = createRoot(container);
      await show();
      await type('oldport');
      expect(rows()).toEqual(['Oldport (Hen Borth)Greater Oldport · choose an area', 'ElmOldport · choose an area']);
      await type('nowhere');
      await wait(250);
      expect(status()).toBe('“nowhere” is not in the list. Type the address in yourself.');
      await type('oldport');
      await click('Oldport (Hen Borth)Greater Oldport · choose an area');
      await click('Beach');
      await click('Mill Lane');
      expect(container.textContent).not.toContain('Check the number with the customer');
      await type('84');
      await click('Use 84 as typed');
      expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: '', locality: 'Oldport'});
    }
    expect(suggested).toEqual([]);
  });

  it('works offline, and says why a place it lacks cannot be searched for', async () => {
    await show();
    await connected(false);
    await type('nowhere');
    expect(status()).toContain('you are offline');
    await type('oldport');
    expect(rows()).toHaveLength(2);
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    expect(rows()).toHaveLength(3);
    expect(suggested).toEqual([]);
  });

  it('says when the list cannot be read, and reads it again', async () => {
    await show();
    await type('old');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    const works = list;
    list = () => new AddressLookupError('unavailable');
    await click('Beach');
    expect(status()).toContain('could not be read');
    list = works;
    await click('Try again');
    expect(rows()).toHaveLength(2);
    // Another list since: from the start.
    list = ({under}) => under ? new AddressLookupError('list_changed') : {rows: towns, total: 3};
    await click('Oldport');
    expect([status(), trail(), label()]).toEqual(['The list of places has changed. Start again from the town.', [], 'Find the address']);
  });

  it('does not fill a street in over a first line the member typed since', async () => {
    let write: (draft: unknown) => void = () => undefined;
    let draft: unknown;
    const Form = () => {
      const [value, setValue] = useState<unknown>(withFoundAddress(undefined, {line1: '', postcode: '', locality: '', region: '', country: ''}));
      [write, draft] = [setValue, value];
      return <AddressFinder address={value} onFound={(address, since) => setValue(withFoundAddress(value, address, since))} />;
    };
    await act(async () => { root.render(<AddressLookupContext.Provider value={{client}}><Form /></AddressLookupContext.Provider>); });
    await wait(0);
    await type('old');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    await click('Beach');
    await click('Mill Lane');
    const theirs = withFoundAddress(undefined, {line1: 'Mine 1', postcode: '', locality: '', region: '', country: ''});
    await act(async () => write(theirs));
    await type('84');
    expect(draft).toEqual(theirs);
    expect(status()).toContain('stays as you typed it');
  });
});

describe('the list as the device answers it', () => {
  it('is read as untrusted data', async () => {
    const good = {title: ' Mill\u0000 Lane ', line: 7, place: {street: 'Mill Lane', locality: 'Oldport', country: 'gbr', district: 'OP1', shared: 'yes'}};
    expect(placeRowsFrom({rows: [good, {title: ''}, {title: 'Nowhere'}, {title: 'Odd', id: 'x', leadsTo: 'planet'}, null, {title: 'T', id: 'a', leadsTo: 'area'}], total: -1})).toEqual({rows: [
      {title: 'Mill Lane', other: '', line: '', near: false, around: false, leads: null, place: {street: 'Mill Lane', locality: 'Oldport', country: '', district: 'OP1', shared: false}},
      {title: 'T', other: '', line: '', near: false, around: false, leads: {id: 'a', step: 'area'}, place: null},
    ], total: 2});
    for (const body of [null, 'x', {rows: 3}]) expect(placeRowsFrom(body)).toEqual({rows: [], total: 0});
    const answers = (lists: unknown) => createAddressLookupClient((async () => new Response(JSON.stringify({available: false, on: false, lists}))) as unknown as typeof fetch).state();
    expect((await answers({...lists, steps: ['street', 'planet', 'town']})).lists?.steps).toEqual(['town', 'street']);
    // No credit to show, or no street to end with: no list.
    for (const bad of [null, {...lists, credit: ''}, {...lists, steps: ['town']}, {...lists, steps: 'town'}]) expect((await answers(bad)).lists).toBeUndefined();
  });
});
