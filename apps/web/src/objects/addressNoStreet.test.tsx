// @vitest-environment happy-dom
// An address without a street also keeps the area it is in, on its second line (ADR 0046 §4.5).
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {activeText, LanguageProvider, loadMessages, type MessageId} from '../i18n';
import {AddressFinder, AddressLookupContext} from '../workspace/AddressFinder';
import type {AddressLookupState, ListedPlace, PlaceQuestion, PlaceRow, PlaceRows} from '../workspace/addressLookup';
import {addressApiValue, addressText, directionsTarget, draftPart, mapsDirectionsUrl, withTypedPart} from './address';
import {withFoundAddress} from './foundAddress';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

/** A made-up country: Oldport with the parishes Beach, North End and Oldport, and the town of Lone with one. */
const state: AddressLookupState = {
  available: false, on: false, provider: null, listsNumbers: false, needsConnection: true, countryUsed: false, pauseMs: 200, minChars: 3,
  lists: {country: 'PT', steps: ['town', 'area', 'street', 'number', 'postcode'], parishes: true, credit: 'Example Survey', statements: [], licence: '', minChars: 2},
};
const said = {other: '', line: '', near: false, around: false, shared: false};
const place = (title: string, step: 'area' | 'street', more: Partial<PlaceRow> = {}) => ({...said, title, ...more, leads: {id: title, step}, place: null}) as PlaceRow;
const listed = (more: Partial<ListedPlace>): ListedPlace => ({street: '', locality: 'Oldport', region: '', country: 'PT', district: '', shared: false, twice: false, ...more});
const code = (postcode: string, area: string, more: Partial<ListedPlace> = {}): PlaceRow => ({...said, title: postcode, leads: null, place: listed({postcode, area, ...more})});
const answers: Record<string, PlaceRow[]> = {
  town: [place('Oldport', 'area', {kind: 'municipality'}), place('Beach', 'street', {line: 'Oldport', kind: 'parish', foundBy: 'Union of Beach and Old Sands'}), place('Lone', 'street', {kind: 'municipality'}), place('Oldport', 'street', {line: 'Oldport', kind: 'parish'})],
  area: [place('Beach', 'street', {foundBy: 'Union of Beach and Old Sands'}), place('North End', 'street'), place('Oldport', 'street', {line: 'X'})],
  street: [{...said, title: 'Rua Castelo', leads: {id: 'castelo', step: 'number'}, place: listed({street: 'Rua Castelo', area: 'Beach', postcodes: ['1000-003']})}],
  'postcode:Beach': [code('1000-010', 'Beach'), code('1000-020', 'North End')],
  'postcode:North End': [code('1000-020', 'North End')],
  'postcode:Oldport': [code('1000-010', 'Beach'), code('1000-020', 'North End'), code('1000-030', 'Oldport')],
  'postcode:Lone': [code('2000-001', 'Hill', {locality: 'Lone'})],
};
const list = async ({step, under, text}: PlaceQuestion): Promise<PlaceRows> => {
  const rows = (answers[step] ?? answers[`${step}:${under}`] ?? []).filter(row => row.title.toLowerCase().includes(text.toLowerCase()) || row.foundBy?.toLowerCase().includes(text.toLowerCase()));
  return {rows, total: rows.length};
};
const client = {state: async () => state, suggest: async () => [], place: async () => null, list};

let container: HTMLDivElement;
let root: Root;
let draft: unknown;
let write: (next: unknown) => void;

const plain = (text: string | null | undefined) => (text ?? '').replace(/[⁨⁩]/g, '');
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
/** The page's own words, in the language it is shown in. */
const say = (id: MessageId, values?: Record<string, string>) => plain(activeText(id, values));
const field = (name: string) => {
  const label = [...container.querySelectorAll('label')].find(item => plain(item.textContent) === name);
  const input = label && document.getElementById(label.htmlFor);
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${name} in ${plain(container.textContent)}`);
  return input;
};
const type = async (name: string, value: string) => {
  const input = field(name);
  await act(async () => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value')?.set?.call(input, value); input.dispatchEvent(new Event('input', {bubbles: true})); });
  await wait(130);
};
/** Presses the button or row that begins with `name`. */
const press = async (name: string) => {
  const found = [...container.querySelectorAll('button')].find(item => plain(item.textContent).startsWith(name));
  if (!found) throw new Error(`no button ${name} in ${plain(container.textContent)}`);
  await act(async () => found.click());
  await wait(10);
};
const house = (name: string) => type(say('address_lookup.steps.house'), name);
const part = (key: 'line1' | 'line2' | 'locality' | 'postcode') => draftPart(draft, key);
const typeInto = (key: 'line1' | 'line2', text: string) => act(async () => write(withTypedPart(draft, key, text)));

function Box() {
  const [now, setNow] = useState<unknown>();
  [draft, write] = [now, setNow];
  return <AddressFinder address={now} onFound={(address, since) => setNow((held: unknown) => withFoundAddress(held, address, since))} />;
}
const find = async (text: string, ...rows: string[]) => { await type(say('address_lookup.find.label'), text); for (const row of rows) await press(row); };
const noStreet = async (...rows: string[]) => { await find('old', ...rows); await press(say('address_lookup.steps.no_street')); };

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

describe.each(['en', 'pt-PT'])('an address without a street, in %s', language => {
  beforeEach(async () => {
    const messages = await loadMessages(language);
    await act(async () => root.render(<LanguageProvider initial={{language, messages}} preferred={[language]}><AddressLookupContext.Provider value={{client}}><Box /></AddressLookupContext.Provider></LanguageProvider>));
    await wait(0);
    expect(say('address_lookup.steps.no_street')).toBe(language === 'en' ? 'The address has no street' : 'A morada não tem rua');
  });

  it('keeps its parish on the second line, by the name the list shows', async () => {
    await noStreet('Oldport', 'Beach');
    expect([part('line1'), part('line2')]).toEqual(['', 'Beach']);
    await house('Casa da Eira');
    await press('1000-010');
    expect(addressApiValue(draft)).toEqual({line1: 'Casa da Eira', line2: 'Beach', postcode: '1000-010', locality: 'Oldport', country: 'PT'});
  });

  it('does so for a parish found in the first box, by its other name too, and with no postcode', async () => {
    await find('union', 'Beach');
    await press(say('address_lookup.steps.no_street'));
    await house('Casa da Eira');
    await press(say('address_lookup.steps.no_postcode'));
    expect([part('line1'), part('line2'), part('postcode')]).toEqual(['Casa da Eira', 'Beach', '']);
  });

  it('never writes over a second line the member typed, nor back into one they emptied', async () => {
    await typeInto('line2', 'By the well');
    await noStreet('Oldport', 'Beach');
    await house('Casa da Eira');
    await press('1000-010');
    expect(part('line2')).toBe('By the well');
    await typeInto('line2', '');
    await noStreet('Oldport', 'Beach');
    await typeInto('line2', 'By the well');
    await house('Casa Nova');
    expect(part('line2')).toBe('By the well');
    await typeInto('line2', '');
    await house('Casa Nova 2');
    await press('1000-010');
    expect([part('line1'), part('line2')]).toEqual(['Casa Nova 2', '']);
  });

  it('does not repeat the town, or the name typed on the first line', async () => {
    await find('old', 'Oldport', 'OldportX');
    // The town is not known from a street here.
    await type(say('address_lookup.steps.street', {place: 'Oldport'}), 'zzz');
    await press(say('address_lookup.steps.no_street'));
    expect(part('line2')).toBe('');
    await press('1000-030');
    expect([part('line2'), part('locality')]).toEqual(['', 'Oldport']);
    // Found in the first box, where only a street or a postcode says the town.
    await noStreet(`Oldport${say('address_lookup.steps.parish_kind')}`);
    expect([part('line2'), part('locality')]).toEqual(['', 'Oldport']);
    await press('1000-030');
    await noStreet('Oldport', 'North End');
    await house('north end');
    expect([part('line1'), part('line2')]).toEqual(['north end', '']);
    await house('Casa Velha, North End');
    expect(part('line2')).toBe('');
    await house('North End Farm');
    expect(part('line2')).toBe('North End');
  });

  it('leaves the parish out when the postcode picked is of another', async () => {
    await noStreet('Oldport', 'Beach');
    expect(part('line2')).toBe('Beach');
    await press('1000-020');
    expect([part('line2'), part('postcode')]).toEqual(['', '1000-020']);
    // Nor is the other one taken, where the parish picked has the town's name and no street says so.
    await find('old', 'Oldport', 'OldportX');
    await type(say('address_lookup.steps.street', {place: 'Oldport'}), 'zzz');
    await press(say('address_lookup.steps.no_street'));
    await press('1000-010');
    expect([part('line2'), part('postcode')]).toEqual(['', '1000-010']);
  });

  it('takes the parish from the postcode when none was picked', async () => {
    await noStreet('Oldport', say('address_lookup.steps.all_of', {place: 'Oldport'}));
    expect(part('line2')).toBe('');
    await press('1000-020');
    expect(part('line2')).toBe('North End');
    // Nobody said which it is.
    await noStreet('Oldport', say('address_lookup.steps.all_of', {place: 'Oldport'}));
    await press(say('address_lookup.steps.no_postcode'));
    expect(part('line2')).toBe('');
    // A town with one parish.
    await find('lone', 'Lone');
    await press(say('address_lookup.steps.no_street'));
    await press('2000-001');
    expect([part('line2'), part('locality')]).toEqual(['Hill', 'Lone']);
  });

  it('takes its own parish away again with the address it was of', async () => {
    await noStreet('Oldport', 'Beach');
    await press('1000-010');
    await noStreet('Oldport', 'North End');
    await press('1000-020');
    expect(part('line2')).toBe('North End');
    await find('old', 'Oldport', 'Beach', 'Rua Castelo');
    expect([part('line1'), part('line2')]).toEqual(['Rua Castelo', '']);
    // A second line of the member's stays, as before.
    await typeInto('line2', 'By the well');
    await press(say('address_lookup.number.no_number'));
    expect([part('line1'), part('line2'), part('postcode')]).toEqual(['Rua Castelo', 'By the well', '1000-003']);
  });

  it('reads between the house and the town, on the page and in directions', async () => {
    await noStreet('Oldport', 'Beach');
    await house('Casa da Eira');
    await press('1000-010');
    const value = addressApiValue(draft);
    expect(addressText(value, 'en')).toBe('Casa da Eira, Beach, 1000-010 Oldport, Portugal');
    expect(directionsTarget(value)).toEqual({address: 'Casa da Eira, Beach, Oldport, 1000-010, PT'});
    expect(new URL(mapsDirectionsUrl(value) ?? '').searchParams.get('daddr')).toBe('Casa da Eira, Beach, Oldport, 1000-010, PT');
    // One too long for a maps app loses the parish, never the house's town or postcode.
    const long = 'x'.repeat(170);
    expect(directionsTarget({...value, line1: long})).toEqual({address: `${long}, Beach, Oldport, 1000-010, PT`});
    expect(directionsTarget({...value, line1: long, line2: 'y'.repeat(30)})).toEqual({address: `${long}, Oldport, 1000-010, PT`});
  });
});
