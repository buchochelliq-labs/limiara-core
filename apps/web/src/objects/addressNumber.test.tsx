// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AddressFinder, AddressLookupContext} from '../workspace/AddressFinder';
import {AddressLookupError, notAvailable, readAddressLookupState, type AddressLookupState, type AddressSuggestion, type FoundAddress, type FoundPlace} from '../workspace/addressLookup';
import {SavedAddressesContext, type FindSavedAddresses} from '../workspace/savedAddresses';
import {AddressInput} from './AddressField';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectsClient} from './api';
import {withFoundAddress} from './foundAddress';
import {savedAddressesFrom} from './savedAddresses';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const appleMaps: AddressLookupState = {available: true, on: true, provider: 'Apple Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 200, minChars: 3};
let state: AddressLookupState;
const garrett: FoundPlace = {line1: 'Rua Garrett', street: 'Rua Garrett', number: '', postcode: '1200-203', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};
const streets: AddressSuggestion[] = [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'}, {title: 'Rua Garrett', subtitle: 'Lagos, Portugal'}];

/** The street as it goes into the address. */
const street: FoundAddress = {line1: 'Rua Garrett', postcode: '1200-203', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};

let container: HTMLDivElement;
let root: Root;
let filled: FoundAddress[];
let suggested: string[];
let placed: string[];
let ids: (string | undefined)[];
let suggest: (text: string) => AddressSuggestion[] | Error;
let place: (text: string) => FoundPlace | null | Error;

const answer = <T,>(value: T | Error): T => { if (value instanceof Error) throw value; return value; };
const client = {
  state: async () => state,
  suggest: async (text: string) => { suggested.push(text); return answer(suggest(text)); },
  list: async () => ({rows: [], total: 0}),
  place: async (text: string, _?: AbortSignal, id?: string) => { placed.push(text); ids.push(id); return answer(place(text)); },
};
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const text = () => (container.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const box = () => container.querySelector('input') as HTMLInputElement;
const label = () => container.querySelector(`label[for="${CSS.escape(box().id)}"]`)?.textContent;
const type = async (value: string) => {
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box()), 'value')?.set;
  await act(async () => { setter?.call(box(), value); box().dispatchEvent(new Event('input', {bubbles: true})); });
};
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.textContent ?? '').replace(/[\u2068\u2069]/g, '') === name);
const click = async (name: string) => { const found = button(name); if (!found) throw new Error(`no button ${name} in ${text()}`); await act(async () => { found.focus(); found.click(); }); };
const rows = () => [...container.querySelectorAll('.address-finder__suggestion')].map(item => item.textContent);

/** The finder over a draft of its own, as a form holds one. */
function Box() {
  const [draft, setDraft] = useState<unknown>();
  return <AddressFinder address={draft} onFound={(address, since) => { filled.push(address); setDraft(withFoundAddress(draft, address, since)); }} />;
}

async function show(saved: FindSavedAddresses | null = null) {
  await act(async () => { root.render(<AddressLookupContext.Provider value={{client}}><SavedAddressesContext.Provider value={saved}><Box /><input id="elsewhere" /></SavedAddressesContext.Provider></AddressLookupContext.Provider>); });
  await wait(0);
}
async function pickStreet() {
  await type('Rua Garrett');
  await wait(250);
  await click('Rua GarrettLisboa, Portugal');
  await wait(0);
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  [filled, suggested, placed, ids] = [[], [], [], []];
  state = appleMaps;
  suggest = asked => /\d/.test(asked) ? [{title: 'Rua Garrett 73', subtitle: 'Peniche, Portugal'}, {title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'}] : streets;
  place = asked => asked.includes('73') ? {...garrett, line1: 'Rua Garrett 73', number: '73'} : garrett;
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

describe('a street picked without a number', () => {
  it('stays, and asks for the number with the focus there', async () => {
    await show();
    await pickStreet();
    // The street goes into the address at once.
    expect(filled).toEqual([street]);
    expect(label()).toBe('House number or name');
    expect(document.activeElement).toBe(box());
    expect(container.querySelector('.address-finder__street')?.textContent).toBe('Rua GarrettLisboaChange');
    // The box says which street it is about.
    expect(container.querySelector(`#${CSS.escape(box().getAttribute('aria-describedby') ?? '')}`)?.textContent).toBe('Rua GarrettLisboa');
    // One search and one address asked for, and nothing more until the member types.
    await wait(300);
    expect([suggested, placed]).toEqual([['Rua Garrett'], ['Rua Garrett, Lisboa, Portugal']]);
  });

  it('suggests the number typed, on that street first, and fills the whole address in', async () => {
    await show();
    await pickStreet();
    await type('7');
    await wait(50);
    await type('73');
    await wait(250);
    // One lookup for each pause, not for each key.
    expect(suggested).toEqual(['Rua Garrett', 'Rua Garrett 73, Lisboa']);
    expect(rows()).toEqual(['Rua Garrett 73Lisboa, Portugal', 'Rua Garrett 73Peniche, Portugal']);
    expect(container.querySelector('[role="status"]')?.textContent).toContain('2 addresses to choose from.');
    expect(button('Use 73 as typed')).toBeUndefined();
    await click('Rua Garrett 73Lisboa, Portugal');
    await wait(0);
    expect(placed[1]).toBe('Rua Garrett 73, Lisboa, Portugal');
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 73'});
    // Back to an empty search, with the focus on the line that says what happened.
    expect(document.activeElement?.textContent?.replace(/[\u2068\u2069]/g, '')).toBe('Filled in from Apple Maps. Check it before you go on.');
    expect([label(), box().value]).toEqual(['Find the address', '']);
  });

  it('writes the number first where the country does', async () => {
    place = () => ({line1: 'Downing Street', street: 'Downing Street', number: '', postcode: 'SW1A 2AA', locality: 'London', region: 'England', country: 'GB'});
    await show();
    await pickStreet();
    await type('10');
    await wait(250);
    expect(suggested[1]).toBe('10 Downing Street, London');
  });

  it('offers a number the maps do not know as typed, without the street’s postcode', async () => {
    suggest = asked => /\d/.test(asked) ? [{title: 'Rua de Almeida Garrett 999', subtitle: 'São João da Talha, Portugal'}] : streets;
    await show();
    await pickStreet();
    await type('999');
    expect(button('Use 999 as typed')).toBeUndefined();
    await wait(250);
    expect(text()).toContain('Apple Maps does not suggest number 999 on this street. Filled in with the number you typed. Check it and add the postcode before you go on.');
    expect(rows()).toEqual(['Rua de Almeida Garrett 999São João da Talha, Portugal']);
    await click('Use 999 as typed');
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 999', postcode: ''});
    expect(text()).toContain('Filled in with the number you typed. Check it and add the postcode before you go on.');
    // Only the street was looked up: never the number the maps do not know.
    expect(placed).toHaveLength(1);
  });

  it('uses the street alone when there is no number, asking nothing more', async () => {
    await show();
    await pickStreet();
    await click('There is no number');
    expect(filled.at(-1)).toEqual(street);
    expect([suggested.length, placed.length]).toEqual([1, 1]);
  });

  it('keeps the number typed when the maps suggest it but answer the street', async () => {
    place = () => garrett;
    await show();
    await pickStreet();
    await type('73');
    await wait(250);
    await click('Rua Garrett 73Lisboa, Portugal');
    await wait(0);
    expect(filled.at(-1)).toMatchObject({line1: 'Rua Garrett 73', postcode: ''});
  });

  it('goes back to the search as it was with Change, asking nothing again', async () => {
    await show();
    await pickStreet();
    await click('Change');
    await wait(300);
    expect([label(), box().value]).toEqual(['Find the address', 'Rua Garrett']);
    expect(document.activeElement).toBe(box());
    expect(rows()).toHaveLength(2);
    expect(suggested).toEqual(['Rua Garrett']);
  });

  it('does not submit the form around it with Enter, nor take the focus from another field', async () => {
    let answerPlace: (found: FoundPlace) => void = () => undefined;
    const original = client.place;
    client.place = () => new Promise(resolve => { answerPlace = resolve; });
    try {
      await show();
      await pickStreet();
      act(() => document.getElementById('elsewhere')?.focus());
      await act(async () => { answerPlace(garrett); });
      expect(label()).toBe('House number or name');
      expect(document.activeElement?.id).toBe('elsewhere');
      const enter = new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true});
      act(() => { box().dispatchEvent(enter); });
      expect(enter.defaultPrevented).toBe(true);
    } finally { client.place = original; }
  });

  it('says why no number is suggested, and takes it as typed', async () => {
    suggest = asked => /\d/.test(asked) ? new AddressLookupError('daily_limit') : streets;
    await show();
    await pickStreet();
    await type('7');
    await wait(250);
    expect(text()).toContain('Today’s address suggestions are used up.');
    await type('73');
    await wait(250);
    // Used up: nothing more is asked, and the number can still be used.
    expect(suggested).toHaveLength(2);
    expect(text()).toContain('Today’s address suggestions are used up.');
    await click('Use 73 as typed');
    expect(filled.at(-1)?.line1).toBe('Rua Garrett 73');
  });

  it.each([['off', 'Address suggestions are off for this workspace.'], ['failed', 'Apple Maps could not be reached.']] as const)('goes on when a lookup answers %s', async (problem, said) => {
    suggest = asked => /\d/.test(asked) ? new AddressLookupError(problem) : streets;
    await show();
    await pickStreet();
    await type('73');
    await wait(250);
    expect(text()).toContain(said);
    expect(button('Use 73 as typed')).toBeDefined();
    expect(button('There is no number')).toBeDefined();
  });

  it('asks again when the shell says it was too fast: that one was never sent', async () => {
    let refused = 0;
    suggest = asked => /\d/.test(asked) ? (refused++ === 0 ? new AddressLookupError('too_fast') : [{title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'}]) : streets;
    await show();
    await pickStreet();
    await type('73');
    await wait(300);
    expect(text()).toContain('Searching');
    expect(button('Use 73 as typed')).toBeUndefined();
    await wait(1_050);
    expect(rows()).toEqual(['Rua Garrett 73Lisboa, Portugal']);
  });

  it('keeps the street when the phone goes offline', async () => {
    await show();
    await pickStreet();
    const spy = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    try {
      await act(async () => { window.dispatchEvent(new Event('offline')); });
      await type('73');
      await wait(250);
      expect(suggested).toHaveLength(1);
      expect(text()).toContain('You are offline, so numbers can’t be suggested.');
      await click('Use 73 as typed');
      expect(filled.at(-1)?.line1).toBe('Rua Garrett 73');
    } finally { spy.mockRestore(); }
  });

  it('does not call a number unknown when no country was asked for', async () => {
    state = {...appleMaps, countryUsed: false};
    suggest = asked => /\d/.test(asked) ? [] : streets;
    await show();
    await pickStreet();
    await type('73');
    await wait(250);
    expect(text()).toContain('Apple Maps suggested no number 73 here. That does not mean it is wrong.');
    expect(text()).not.toContain('does not suggest');
  });

  it('takes the one exact match with Enter, and nothing when there are two or none', async () => {
    await show();
    await pickStreet();
    const enter = () => act(async () => { box().dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true})); });
    await type('73');
    await enter();
    expect(placed).toHaveLength(1);
    await wait(250);
    await enter();
    await wait(0);
    expect(placed[1]).toBe('Rua Garrett 73, Lisboa, Portugal');
    expect(filled.at(-1)?.line1).toBe('Rua Garrett 73');
    suggest = asked => /\d/.test(asked) ? [{title: 'Rua Garrett 7', subtitle: '1200-203 Lisboa'}, {title: 'Rua Garrett 7', subtitle: '1200-205 Lisboa'}] : streets;
    await pickStreet();
    await type('7');
    await wait(250);
    await enter();
    expect(placed).toHaveLength(3);
  });

  it('asks for the house without its floor and flat, and keeps those', async () => {
    await show();
    await pickStreet();
    await type('73 2.º Dto');
    await wait(250);
    expect(suggested[1]).toBe('Rua Garrett 73, Lisboa');
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 73', postcode: '', floor: '2.º', unit: 'Dto'});
    expect(button('Use 73 2.º Dto as typed')).toBeUndefined();
    await click('Rua Garrett 73Lisboa, Portugal');
    await wait(0);
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 73', floor: '2.º', unit: 'Dto'});
  });

  it('says again where an address came from, in the one live region', async () => {
    place = () => ({...garrett, line1: 'Rua Garrett 73', number: '73'});
    await show();
    const region = container.querySelector('[role="status"]');
    for (const _ of [1, 2]) {
      await pickStreet();
      expect(container.querySelector('[role="status"]')).toBe(region);
      expect(text()).toContain('Filled in from Apple Maps.');
      expect(document.activeElement).toBe(region);
      await type('Rua');
      expect(region?.textContent).not.toContain('Filled in');
    }
    place = asked => asked.includes('73') ? {...garrett, line1: 'Rua Garrett 73', number: '73'} : garrett;
    await pickStreet();
    // The same one on the number's step.
    expect(container.querySelector('[role="status"]')).toBe(region);
  });

  it('shows what the maps answer as text', async () => {
    place = () => ({...garrett, street: '<img src=x onerror=alert(1)>', line1: '<img src=x>'});
    await show();
    await pickStreet();
    expect(container.querySelector('img')).toBeNull();
    expect(text()).toContain('<img src=x onerror=alert(1)>');
  });
});

describe('another provider', () => {
  it('that works on the device is asked offline too', async () => {
    const spy = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
    try {
      state = {...appleMaps, needsConnection: false};
      await show();
      await pickStreet();
      await type('73');
      await wait(250);
      expect(suggested).toHaveLength(2);
      expect(text()).not.toContain('offline');
    } finally { spy.mockRestore(); }
  });

  it('is given back its own id for a suggestion, which is never shown', async () => {
    suggest = () => [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal', id: 'reg:77/ã'}];
    await show();
    await pickStreet();
    expect(ids).toEqual(['reg:77/ã']);
    expect(container.innerHTML).not.toContain('reg:77');
  });

  const houses = ['12', '70', '73', '7'].map(number => ({title: `Rua Garrett ${number}`, subtitle: '1200-203 Lisboa'}));
  beforeEach(() => {
    state = {...appleMaps, provider: 'Town Register', listsNumbers: true};
    // It answers what the street really has, whatever number is asked for, and more than Apple Maps ever does.
    suggest = asked => asked === 'Rua Garrett' ? streets : houses;
  });

  it('is named as the shell names it, never as Apple', async () => {
    await show();
    await pickStreet();
    await type('999');
    await wait(250);
    expect(text()).toContain('Town Register does not suggest number 999 on this street.');
    await click('Change');
    expect(container.querySelector('.address-finder__source')?.textContent).toContain('Town Register');
    expect(container.innerHTML).not.toContain('Apple');
  });

  it('that knows the street’s numbers offers them before one is typed, then narrows', async () => {
    await show();
    await pickStreet();
    await wait(250);
    expect(suggested).toEqual(['Rua Garrett', 'Rua Garrett, Lisboa']);
    expect(rows()).toEqual(houses.map(({title, subtitle}) => title + subtitle));
    // Nothing is said to be wrong before a number is typed, and there is none to use as typed.
    expect(text()).not.toContain('does not suggest');
    expect(text()).not.toContain('as typed');
    await type('7');
    await wait(250);
    expect(rows()).toEqual(['7', '70', '73'].map(number => `Rua Garrett ${number}1200-203 Lisboa`));
    expect(button('Use 7 as typed')).toBeUndefined();
    await click('Rua Garrett 731200-203 Lisboa');
    await wait(0);
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 73'});
  });

  it('is not said to lack a number before one is typed, nor beside those that begin with it', async () => {
    suggest = asked => asked === 'Rua Garrett' ? streets : asked === 'Rua Garrett, Lisboa' ? [] : houses.slice(0, 3);
    await show();
    await pickStreet();
    await wait(250);
    expect(suggested).toHaveLength(2);
    expect(text()).not.toContain('does not suggest');
    // 70 and 73 are there, 7 is not: it can still be used as typed.
    await type('7');
    await wait(250);
    expect(rows()).toHaveLength(2);
    expect(text()).not.toContain('does not suggest');
    expect(button('Use 7 as typed')).toBeDefined();
  });

  it('keeps the number picked, not the one typed, when the address leaves it out', async () => {
    place = () => garrett;
    await show();
    await pickStreet();
    await type('7');
    await wait(250);
    await click('Rua Garrett 731200-203 Lisboa');
    await wait(0);
    expect(filled.at(-1)).toEqual({...street, line1: 'Rua Garrett 73', postcode: ''});
  });

  it('that answers whole addresses fills one in at once', async () => {
    suggest = () => houses;
    await show();
    await type('Rua Garrett 73');
    await wait(250);
    await click('Rua Garrett 731200-203 Lisboa');
    await wait(0);
    expect(filled.at(-1)?.line1).toBe('Rua Garrett 73');
  });

  it('offers no box where there is none, and none the shell does not name', async () => {
    state = {...appleMaps, available: false, on: false, provider: null};
    await show();
    expect(container.querySelector('.address-finder')).toBeNull();
    const body = {available: true, on: true, pauseMs: 300};
    expect(await readAddressLookupState(async () => new Response(JSON.stringify(body)))).toEqual(notAvailable);
    expect(await readAddressLookupState(async () => new Response(JSON.stringify({...body, provider: 'Town Register', listsNumbers: true, engine: 'town-register'})))).toMatchObject({available: true, provider: 'Town Register', listsNumbers: true, needsConnection: true, countryUsed: false});
    expect(await readAddressLookupState(async () => new Response(JSON.stringify({...body, provider: 'Town Register', needsConnection: false, countryUsed: true})))).toMatchObject({needsConnection: false, countryUsed: true});
  });
});

describe('addresses saved on the picked street', () => {
  it('are offered below, and one fills in with its door without asking the maps', async () => {
    const asked: string[][] = [];
    await show(async (street, town) => { asked.push([street, town]); return [{record: 'João Ferreira', text: 'Rua Garrett 12, 2.º Esq, 1200-204 Lisboa', address: {line1: 'Rua Garrett 12', line2: '', postcode: '1200-204', locality: 'Lisboa', region: '', country: 'PT', building: '', unit: 'Esq', floor: '2.º'}}]; });
    await pickStreet();
    expect(asked).toEqual([['Rua Garrett', 'Lisboa']]);
    expect(text()).toContain('Saved on this street');
    await type('73');
    await wait(250);
    expect(asked).toHaveLength(1);
    await click('Rua Garrett 12, 2.º Esq, 1200-204 LisboaJoão Ferreira');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua Garrett 12', floor: '2.º', unit: 'Esq'});
    expect(text()).toContain('Filled in from a saved address. Check it before you go on.');
    expect(placed).toHaveLength(1);
  });

  it('are left out when they cannot be read', async () => {
    await show(async () => { throw new Error('no'); });
    await pickStreet();
    expect(label()).toBe('House number or name');
    expect(text()).not.toContain('Saved on this street');
  });

  it('bring their door into the address box', async () => {
    let value: unknown = ['', 'Old line', '', '', '', '', '', '', '', '', '', '', '', ''];
    const render = () => root.render(<AddressLookupContext.Provider value={{client}}><SavedAddressesContext.Provider value={async () => [{record: 'João', text: 'Rua Garrett 12', address: {line1: 'Rua Garrett 12', line2: '', postcode: '1200-204', locality: 'Lisboa', region: '', country: 'PT', building: 'Aurora', unit: 'Esq', floor: '2.º'}}]}><AddressInput label="Address" value={value} onChange={next => { value = next; render(); }} /></SavedAddressesContext.Provider></AddressLookupContext.Provider>);
    await act(async () => render());
    await wait(0);
    await pickStreet();
    await click('Rua Garrett 12João');
    expect(value).toEqual(['Rua Garrett 12', '', 'Lisboa', '', '1200-204', 'PT', '', '', 'Aurora', 'Esq', '2.º', '', '', '']);
  });
});

describe('finding saved addresses', () => {
  const described = (apiName: string, address: boolean) => ({apiName, fields: address ? [{apiName: 'x:where', type: 'address'}] : [{apiName: 'x:note', type: 'text'}]}) as unknown as ObjectDescription;
  const values: Record<string, unknown> = {
    a: {line1: 'Rua Garrett 12', floor: '2.º', unit: 'Esq', postcode: '1200-204', locality: 'Lisboa', country: 'PT', latitude: 38.7, longitude: -9.1},
    b: {line1: 'Rua Garrett 12', floor: '2.º', unit: 'Esq', postcode: '1200-204', locality: 'LISBOA', country: 'PT'},
    c: {line1: 'Rua Garrett 40', locality: 'Lagos', country: 'PT'},
    d: {masked: '•••'},
    e: {line1: 'Rua Augusta 4', locality: 'Lisboa', country: 'PT'},
  };
  const objects = (calls: string[]) => ({
    ...createFixtureObjectsClient(),
    async search(q: string, options = {}) { calls.push(`search ${q} ${JSON.stringify(options)}`); return [
      {object: 'x:place', label: '', pluralLabel: '', hasMore: false, records: [...Object.keys(values), 'gone'].map(id => ({id, name: `Record ${id}`, fields: {}}))},
      {object: 'x:memo', label: '', pluralLabel: '', hasMore: false, records: [{id: 'm', name: 'Memo', fields: {}}]},
    ]; },
    async describe(apiName: string) { return described(apiName, apiName === 'x:place'); },
    async getRecord(apiName: string, id: string) {
      calls.push(`read ${apiName} ${id}`);
      if (id === 'gone') throw new ObjectsApiError('missing');
      return {id, name: `Record ${id}`, values: {'x:where': values[id]}};
    },
  }) as unknown as ObjectsClient;

  it('reads them through the engine as the member, on that street and town only, each once', async () => {
    const calls: string[] = [];
    const found = await savedAddressesFrom(objects(calls), 'en')('Rua Garrett', 'Lisboa', new AbortController().signal);
    expect(calls[0]).toBe('search Rua Garrett Lisboa {"limit":5}');
    // A record of an object with no address is not read.
    expect(calls).not.toContain('read x:memo m');
    // Not the other town or street, the hidden one, or the one that is gone; no map position goes with it.
    expect(found).toEqual([{record: 'Record a', text: 'Rua Garrett 12, 2.º Esq, 1200-204 Lisboa', address: {line1: 'Rua Garrett 12', line2: '', postcode: '1200-204', locality: 'Lisboa', region: '', country: 'PT', building: '', unit: 'Esq', floor: '2.º'}}]);
  });

  it('still offers the others when one object cannot be described', async () => {
    const client = objects([]);
    const describeObject = client.describe.bind(client);
    client.describe = async (apiName, signal) => { if (apiName === 'x:memo') throw new ObjectsApiError('denied'); return describeObject(apiName, signal); };
    expect(await savedAddressesFrom(client)('Rua Garrett', 'Lisboa', new AbortController().signal)).toHaveLength(1);
  });

  it('asks nothing without a town', async () => {
    const calls: string[] = [];
    expect(await savedAddressesFrom(objects(calls))('Rua Garrett', '', new AbortController().signal)).toEqual([]);
    expect(calls).toEqual([]);
  });
});
