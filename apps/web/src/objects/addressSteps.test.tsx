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
const lists = {country: 'GB', steps: ['town' as const, 'area' as const, 'street' as const], credit: 'Example Survey', statements: ['Contains example data.'], licence: 'Example Licence', minChars: 2};
const maps: AddressLookupState = {available: true, on: true, provider: 'Example Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 200, minChars: 3, lists};
const none: AddressLookupState = {...maps, available: false, on: false, provider: null};
const place = (title: string, step: 'area' | 'street', line = '', more: Partial<PlaceRow> = {}): PlaceRow => ({title, other: '', line, near: false, around: false, shared: false, ...more, leads: {id: title, step}, place: null}) as PlaceRow;
const road = (title: string, line = '', district = 'OP1', shared = false, near = false): PlaceRow => ({title, other: '', line, near, around: false, shared: false, leads: null, place: {street: title, locality: 'Oldport', region: '', country: 'GB', district, shared, twice: false}});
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

/** The box as at first, over what the test changed. */
const again = async () => { await act(async () => root.unmount()); root = createRoot(container); await show(); };
const toBeach = async () => { await type('old'); await click('Oldport (Hen Borth)Greater Oldport · choose an area'); await click('Beach'); };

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
    const mill = listedStreet({street: 'Mill Lane', locality: 'Oldport', region: '', country: 'GB', district: 'OP1', shared: false, twice: false});
    const answer = found('') as FoundPlace;
    expect(isListedPostcode(answer, mill, '84')).toBe(true);
    expect(isListedPostcode({...answer, street: 'Mill Ln'}, mill, '84')).toBe(true);
    for (const wrong of [{postcode: ''}, {postcode: 'OP11 4NZ'}, {postcode: 'XX1 4NZ'}, {street: 'Old Mill Lane'}, {street: ''}, {number: ''}, {number: '2'}, {number: '84A'}, {number: '8-4'}, {number: '8/4'}]) expect(isListedPostcode({...answer, ...wrong}, mill, '84')).toBe(false);
    // Nor the other way round; a letter after the number is written in several ways.
    expect(['8-4', '84-A', '84 a'].map(number => isListedPostcode({...answer, number: number === '8-4' ? '84' : '84A'}, mill, number))).toEqual([false, true, true]);
    expect(isListedPostcode(answer, {...mill, listed: {district: 'OP1', shared: false, twice: true}}, '84')).toBe(false);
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

  it('takes no postcode from an answer for another number, or for none', async () => {
    for (const wrong of [{number: '', line1: 'Mill Lane'}, {number: '2', line1: '2 Mill Lane'}]) {
      found = () => ({street: 'Mill Lane', postcode: 'OP1 9ZZ', locality: 'Oldport', region: '', country: 'GB', ...wrong});
      await again();
      await toBeach();
      await click('Mill Lane');
      await type('84');
      await wait(250);
      await click('84 Mill LaneOldport, OP1 4NZ');
      expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: ''});
      expect(status()).toContain('add the postcode');
    }
  });

  it('fills in no postcode where two streets cannot be told apart, asks no maps, and says why', async () => {
    list = ({step}) => {
      const rows = step === 'town' ? towns : step === 'area' ? areas : [road('Mill Lane')].map(row => ({...row, place: row.place && {...row.place, twice: true}}) as PlaceRow);
      return {rows, total: rows.length};
    };
    await show();
    await toBeach();
    await click('Mill Lane');
    await type('84');
    await wait(250);
    expect(suggested).toEqual([]);
    expect(status()).toContain('ask the customer for the postcode');
    await click('Use 84 as typed');
    expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: ''});
    expect(status()).toContain('The town may have another street of this name, so ask the customer for the postcode.');
    await toBeach();
    await click('Mill Lane');
    await click('There is no number');
    expect(status()).toContain('ask the customer for the postcode');
  });

  it('carries no postcode of a place the maps name that is not the postcode asked for', async () => {
    found = () => ({line1: '', street: '', number: '', postcode: 'OP1 1AA', locality: 'Oldport', region: 'England', country: 'GB'});
    await show();
    await type('harbour quarter');
    await wait(250);
    await click('Harbour QuarterOldport');
    await wait(150);
    expect([trail(), filled]).toEqual([['Search', 'Oldport'], []]);
    await click('Beach');
    await click('Mill Lane');
    expect(filled.at(-1)).toMatchObject({line1: 'Mill Lane', postcode: ''});
    await type('84');
    await wait(250);
    found = () => ({line1: '84 Mill Lane', street: 'Mill Lane', number: '84', postcode: 'OP1 4NZ', locality: 'Oldport', region: '', country: 'GB'});
    await click('84 Mill LaneOldport, OP1 4NZ');
    expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: 'OP1 4NZ'});
  });

  it('drops an answer that is on its way once the member types something else', async () => {
    const real = client.place;
    let answer: (place: FoundPlace) => void = () => undefined;
    client.place = () => new Promise(resolve => { answer = resolve; });
    try {
      await show();
      await type('zz quarter');
      await wait(250);
      await click('Harbour QuarterOldport');
      await type('zz quarters');
      await wait(250);
      expect((button('Harbour QuarterOldport') as HTMLButtonElement).disabled).toBe(false);
      await act(async () => answer({line1: '84 Mill Lane', street: 'Mill Lane', number: '84', postcode: 'OP1 4NZ', locality: 'Oldport', region: '', country: 'GB'}));
      await wait(150);
      expect([box().value, trail(), filled]).toEqual(['zz quarters', [], []]);
    } finally { client.place = real; }
  });

  it('lets the member pick the town when the list could not be read to its end', async () => {
    const many = Array.from({length: 60}, (_, n) => place(n === 0 || n === 55 ? 'Newport' : `Newport ${n}`, 'street', `Shire ${n}`));
    suggest = () => [{title: 'A town', subtitle: 'Somewhere'}];
    found = () => ({line1: '', street: '', number: '', postcode: '', locality: 'Newport', region: '', country: 'GB'});
    list = ({text, skip}) => !text.startsWith('Newport') ? {rows: [], total: 0} : skip ? new AddressLookupError('unavailable') : {rows: many.slice(0, 50), total: 60};
    await show();
    await type('zz');
    await type('zz town');
    await wait(250);
    await click('A townSomewhere');
    await wait(150);
    expect([trail(), box().value, filled]).toEqual([[], 'Newport', []]);
    expect(status()).toContain('The list could not be read to its end. Pick the right Newport.');
    expect(rows()[0]).toBe('NewportShire 0 · choose a street');
    // Nothing of it could be read: the list's own error, with Try again.
    list = ({text}) => text.startsWith('Newport') ? new AddressLookupError('unavailable') : {rows: [], total: 0};
    await again();
    await type('zz town');
    await wait(250);
    await click('A townSomewhere');
    await wait(150);
    expect([box().value, filled, button('Try again') !== undefined]).toEqual(['Newport', [], true]);
    expect(status()).toContain('could not be read');
  });

  it('starts again in the box when the list is gone after a town was picked', async () => {
    await show();
    await type('oldport');
    await click('Oldport (Hen Borth)Greater Oldport · choose an area');
    list = () => new AddressLookupError('no_list');
    const {lists: _, ...without} = maps;
    state = without;
    await click('Beach');
    await wait(150);
    expect([trail(), document.activeElement]).toEqual([[], box()]);
    expect(status()).toContain('The list of places is no longer there. Start again.');
    // The town typed before is not sent to the maps by itself.
    await wait(400);
    expect([box().value, suggested]).toEqual(['', []]);
  });

  it('goes on from a town the maps name only when it is one in the list’s country, and else lets the member pick', async () => {
    const named = (locality: string, country = 'GB', postcode = ''): FoundPlace => ({line1: '', street: '', number: '', postcode, locality, region: 'Shropshire', country});
    const newports = [place('Newport', 'street', 'Wales', {shared: true}), place('Newport Pagnell', 'street', 'Milton Keynes'), ...Array.from({length: 60}, (_, n) => place(`Newport ${n}`, 'street')), place('Newport', 'street', 'Shropshire', {shared: true})]
      .map((row, n) => ({...row, leads: {id: `np${n}`, step: 'street'}}) as PlaceRow);
    list = ({step, text, skip}) => {
      const from = step === 'town' ? fits([...newports, ...towns], text) : [road('High Street')].map(row => ({...row, place: row.place && {...row.place, locality: 'Newport', region: 'Shropshire'}}) as PlaceRow);
      return {rows: from.slice(skip, skip + 50), total: from.length};
    };
    suggest = () => [{title: 'A town', subtitle: 'Somewhere'}];
    // Another country's town of the same name is not the list's.
    found = () => named('Oldport', 'US');
    await show();
    await type('zz oldport');
    await wait(250);
    await click('A townSomewhere');
    expect([trail(), filled.at(-1)]).toEqual([[], expect.objectContaining({locality: 'Oldport', country: 'US'})]);
    // Two of the name, a page apart: the member says which.
    found = () => named('Newport');
    filled = [];
    await again();
    await type('zz newport');
    await wait(250);
    await click('A townSomewhere');
    await wait(150);
    expect([trail(), box().value, document.activeElement, filled]).toEqual([[], 'Newport', box(), []]);
    expect(status()).toContain('There is more than one Newport.');
    await click('Show more (50 of 63)');
    await click('NewportShropshire · choose a street');
    // Which one stays with it: in the places picked, in the address and in what the maps are asked.
    expect(trail()).toEqual(['Search', 'Newport, Shropshire']);
    await click('High Street');
    expect(filled.at(-1)).toMatchObject({line1: 'High Street', locality: 'Newport', region: 'Shropshire'});
    expect(plain(container.querySelector('.address-finder__street')?.textContent)).toContain('Newport, Shropshire');
    suggested = [];
    await type('5');
    await wait(250);
    expect(suggested).toEqual(['5 High Street, Newport, Shropshire']);
    await click('Change');
    await type('Quay');
    await wait(150);
    list = () => ({rows: [], total: 0});
    await type('Quays');
    await click('Search the maps for “Quays” in Newport, ShropshireSends it to Example Maps');
    await wait(250);
    expect(suggested.at(-1)).toBe('Quays, Newport, Shropshire');
  });

  it('keeps a postcode the maps gave with no street, for a street that can have it', async () => {
    suggest = text => /4hy/i.test(text) ? [{title: 'OP1 4HY', subtitle: 'Oldport'}] : [];
    found = () => ({line1: 'OP1 4HY', street: '', number: '', postcode: 'OP1 4HY', locality: 'Oldport', region: 'England', country: 'GB'});
    await show();
    await type('op1 4hy');
    await wait(250);
    await click('OP1 4HYOldport');
    await wait(150);
    expect(trail()).toEqual(['Search', 'Oldport']);
    expect(filled.at(-1)).toMatchObject({line1: '', postcode: 'OP1 4HY', locality: 'Oldport'});
    expect(status()).toContain('OP1 4HY is filled in. Pick its street.');
    await click('Beach');
    // Not one in another district.
    await click('Far LaneNear Beach');
    expect(filled.at(-1)).toMatchObject({line1: 'Far Lane', postcode: ''});
    await click('Change');
    await click('Mill Lane');
    expect(filled.at(-1)).toMatchObject({line1: 'Mill Lane', postcode: 'OP1 4HY', locality: 'Oldport', region: ''});
    await type('84');
    await wait(250);
    await click('Use 84 as typed');
    expect(filled.at(-1)).toMatchObject({line1: '84 Mill Lane', postcode: 'OP1 4HY'});
    expect(status()).not.toContain('add the postcode');
    // The next address does not get it.
    await toBeach();
    await click('Mill Lane');
    expect(filled.at(-1)).toMatchObject({postcode: ''});
  });

  it('sends nothing because the list failed, and searches the maps when asked to', async () => {
    const works = list;
    list = () => new AddressLookupError('unavailable');
    await show();
    await type('oldport');
    await wait(300);
    expect([suggested, status()]).toEqual([[], expect.stringContaining('could not be read')]);
    expect(button('Try again')).toBeDefined();
    await click('Search the maps for “oldport”Sends it to Example Maps');
    await wait(250);
    expect(suggested).toEqual(['oldport']);
    // Also when only the next rows fail: those there stay.
    suggested = [];
    const many = Array.from({length: 60}, (_, n) => place(`Oldport ${n}`, 'area'));
    list = ({skip}) => skip ? new AddressLookupError('unavailable') : {rows: many.slice(0, 50), total: 60};
    await again();
    await type('oldport');
    await click('Show more (50 of 60)');
    await wait(300);
    expect([suggested, status()]).toEqual([[], expect.stringContaining('could not be read')]);
    expect(rows()).toHaveLength(51);
    list = ({skip}) => ({rows: many.slice(skip, skip + 50), total: 60});
    await click('Try again');
    expect(rows()).toHaveLength(61);
    expect(status()).not.toContain('could not be read');
    // The rows of another text are not offered as if they fitted this one.
    list = () => new AddressLookupError('unavailable');
    await type('elm');
    expect(rows()).toEqual(['Search the maps for “elm”Sends it to Example Maps']);
    list = works;
  });

  it('goes on with the maps when the app says that there is no list any more', async () => {
    await show();
    list = () => new AddressLookupError('no_list');
    const {lists: _, ...without} = maps;
    state = without;
    await type('oldport');
    await wait(300);
    expect(suggested).toEqual(['oldport']);
    expect(status()).not.toContain('could not be read');
  });

  it('does not name a listed street to maps that know its numbers before one is typed', async () => {
    state = {...maps, listsNumbers: true};
    await show();
    await toBeach();
    await click('Mill Lane');
    await wait(300);
    expect(suggested).toEqual([]);
    await type('84');
    await wait(250);
    expect(suggested).toEqual(['84 Mill Lane, Oldport']);
  });

  it('leaves the focus where the member types after a failed Try again', async () => {
    state = none;
    list = () => new AddressLookupError('unavailable');
    await show();
    await type('oldport');
    await click('Try again');
    await wait(150);
    // The button went and came back, and the line that says so has the focus.
    expect(document.activeElement?.id).toMatch(/-filled$/);
    list = () => ({rows: towns, total: 3});
    await act(async () => box().focus());
    await type('oldpor');
    await wait(50);
    expect(document.activeElement).toBe(box());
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
    // Elm was found by where it is, so the town typed is before it.
    await click('ElmOldport · choose an area');
    expect(trail()).toEqual(['Oldport', 'Elm']);
    await click('Beach');
    await click('Mill Lane');
    expect(trail()).toEqual(['Oldport', 'Elm', 'Beach']);
    await click('Change');
    expect(rows()).toEqual(['Mill Lane', 'Far LaneNear Beach']);
    await click('Mill Lane');
    await click('Elm');
    expect(label()).toBe('Area in Elm');
    await click('Oldport');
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
      {title: 'Mill Lane', other: '', line: '', near: false, around: false, shared: false, leads: null, place: {street: 'Mill Lane', locality: 'Oldport', region: '', country: '', district: 'OP1', shared: false, twice: false}},
      {title: 'T', other: '', line: '', near: false, around: false, shared: false, leads: {id: 'a', step: 'area'}, place: null},
    ], total: 2});
    for (const body of [null, 'x', {rows: 3}]) expect(placeRowsFrom(body)).toEqual({rows: [], total: 0});
    const answers = (lists: unknown) => createAddressLookupClient((async () => new Response(JSON.stringify({available: false, on: false, lists}))) as unknown as typeof fetch).state();
    expect((await answers({...lists, steps: ['street', 'planet', 'town']})).lists?.steps).toEqual(['town', 'street']);
    // No credit to show, or no street to end with: no list.
    for (const bad of [null, {...lists, credit: ''}, {...lists, steps: ['town']}, {...lists, steps: 'town'}, {...lists, country: 'Britain'}]) expect((await answers(bad)).lists).toBeUndefined();
  });
});
