// @vitest-environment happy-dom
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {AddressFinder, AddressLookupContext} from '../workspace/AddressFinder';
import {AddressLookupError, createAddressLookupClient, placeRowsFrom, type AddressLookupState, type AddressSuggestion, type FoundAddress, type FoundPlace, type ListedPlace, type PlaceQuestion, type PlaceRow, type PlaceRows} from '../workspace/addressLookup';
import {askedPlace, isInDistrict, isListedPostcode, isOnStreet, listedStreet, numberSuggestions, onlyPostcode} from '../workspace/houseNumber';
import {withFoundAddress} from './foundAddress';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

/** A made-up country whose list has numbers and postcodes: Oldport with the parishes Beach and North End. */
const lists = {country: 'PT', steps: ['town' as const, 'area' as const, 'street' as const, 'number' as const, 'postcode' as const], parishes: true, credit: 'Example Survey', statements: ['Contains example data.'], licence: 'Example Licence', minChars: 2};
const maps: AddressLookupState = {available: true, on: true, provider: 'Example Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 200, minChars: 3, lists};
const alone: AddressLookupState = {...maps, available: false, on: false, provider: null};
const said = {other: '', line: '', near: false, around: false, shared: false};
const place = (title: string, step: 'area' | 'street', more: Partial<PlaceRow> = {}) => ({...said, title, ...more, leads: {id: title, step}, place: null}) as PlaceRow;
const listed = (more: Partial<ListedPlace>): ListedPlace => ({street: '', locality: 'Oldport', region: 'Shire', country: 'PT', district: '', shared: false, twice: false, area: 'Beach', ...more});
const road = (street: string, postcodes: string[], more: Partial<ListedPlace> = {}): PlaceRow => ({...said, title: street, leads: {id: street, step: 'number'}, place: listed({street, district: '1000', postcodes, ...more})});
const door = (street: string, number: string, postcode?: string): PlaceRow => ({...said, title: number, leads: postcode ? null : {id: `${street}/${number}`, step: 'postcode'}, place: listed({street, number, ...(postcode && {postcode})})});
const code = (postcode: string, more: Partial<ListedPlace> = {}, line = ''): PlaceRow => ({...said, title: postcode, line, leads: null, place: listed({postcode, ...more})});

const towns = [place('Oldport', 'area', {line: 'Shire', kind: 'municipality'}), place('Beach', 'street', {line: 'Oldport', kind: 'parish', foundBy: 'Old Sands'})];
const mill = ['1000-001', '1000-002'];
const answers: Record<string, PlaceRow[]> = {
  area: [place('Beach', 'street'), place('North End', 'street')],
  street: [road('Rua São Bento', mill), road('Rua Castelo', ['1000-003']), road('Rua Nova', ['1000-004', '1000-005'], {twice: true})],
  'number:Rua São Bento': [door('Rua São Bento', '2', '1000-001'), door('Rua São Bento', '12'), ...Array.from({length: 58}, (_, n) => door('Rua São Bento', String(120 + n), '1000-002'))],
  'number:Rua Castelo': [door('Rua Castelo', '1', '1000-003')],
  'number:Rua Nova': [door('Rua Nova', '3')],
  'postcode:Rua São Bento/12': mill.map(postcode => code(postcode, {street: 'Rua São Bento', number: '12'})),
  'postcode:Rua São Bento': mill.map(postcode => code(postcode, {street: 'Rua São Bento'})),
  'postcode:Rua Nova': [code('1000-004', {street: 'Rua Nova'}, 'Beach'), code('1000-005', {street: 'Rua Nova', area: 'North End'}, 'North End')],
  'postcode:Beach': Array.from({length: 9}, (_, n) => code(`1000-01${n}`)),
};

let container: HTMLDivElement;
let root: Root;
let state: AddressLookupState;
let questions: PlaceQuestion[];
let suggested: string[];
let filled: FoundAddress[];
let list: (question: PlaceQuestion) => PlaceRows | Error;
let found: (text: string) => FoundPlace | null;
let rewrite: (draft: unknown) => void;
let suggestion: AddressSuggestion;

const client = {
  state: async () => state,
  suggest: async (text: string): Promise<AddressSuggestion[]> => { suggested.push(text); return [suggestion]; },
  place: async (text: string) => found(text),
  list: async (question: PlaceQuestion) => { questions.push(question); const answer = list(question); if (answer instanceof Error) throw answer; return answer; },
};
const fromLists = ({step, under, text, skip}: PlaceQuestion): PlaceRows => {
  const from = step === 'town' ? towns : answers[step] ?? answers[`${step}:${under}`] ?? [];
  const fit = from.filter(row => step === 'number' || step === 'postcode' ? row.title.startsWith(text) : `${row.title} ${row.line} ${row.foundBy ?? ''}`.toLowerCase().includes(text.toLowerCase()));
  return {rows: fit.slice(skip, skip + 50), total: fit.length};
};
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
const labelled = (name: string) => {
  const label = [...container.querySelectorAll('label')].find(item => plain(item.textContent) === name);
  const input = label && document.getElementById(label.htmlFor);
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${name} in ${plain(container.textContent)}`);
  return input;
};
const type = async (name: string, value: string) => {
  const input = labelled(name);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value')?.set;
  await act(async () => { setter?.call(input, value); input.dispatchEvent(new Event('input', {bubbles: true})); });
  await wait(130);
};
const button = (name: string) => [...container.querySelectorAll('button')].find(item => plain(item.textContent) === name);
const click = async (name: string) => { const it = button(name); if (!it) throw new Error(`no button ${name} in ${plain(container.textContent)}`); await act(async () => { it.focus(); it.click(); }); await wait(10); };
const rows = () => [...container.querySelectorAll('.address-finder__suggestion')].map(item => plain(item.textContent));
const status = () => plain(container.querySelector('[role="status"]')?.textContent);
const FIND = 'Find the address';
const NUMBER = 'House number or name';

function Box() {
  const [draft, setDraft] = useState<unknown>();
  rewrite = setDraft;
  return <AddressFinder address={draft} onFound={(address, since) => { filled.push(address); setDraft(withFoundAddress(draft, address, since)); }} />;
}
const show = async () => {
  await act(async () => { root.render(<AddressLookupContext.Provider value={{client}}><Box /></AddressLookupContext.Provider>); });
  await wait(0);
};
const toBeach = async () => { await show(); await type(FIND, 'oldport'); await click('OldportMunicipality · Shire · choose a parish'); await click('Beach'); };
const toStreet = async (name: string) => { await toBeach(); await click(name); };

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  [state, questions, suggested, filled, list] = [maps, [], [], [], fromLists];
  suggestion = {title: 'Rua de São Bento 4', subtitle: 'Oldport, 1000-002'};
  found = () => ({line1: 'Rua de São Bento 4', street: 'Rua de São Bento', number: '4', postcode: '1000-002', locality: 'Oldport', region: 'Shire', country: 'PT'});
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

describe('a list that has numbers and postcodes', () => {
  it('goes on from the street to its numbers, and fills in the whole postcode of the one picked', async () => {
    await show();
    await type(FIND, 'oldport');
    expect(rows().slice(0, 2)).toEqual(['OldportMunicipality · Shire · choose a parish', 'BeachParish · Oldport · Found as “Old Sands”']);
    await click('OldportMunicipality · Shire · choose a parish');
    labelled('Parish in Oldport');
    expect(rows()[0]).toBe('All of OldportIf you are not sure of the parish');
    await click('Beach');
    await click('Rua São Bento');
    expect(filled.at(-1)).toEqual({line1: 'Rua São Bento', postcode: '', locality: 'Oldport', region: 'Shire', country: 'PT'});
    expect(document.activeElement).toBe(labelled(NUMBER));
    expect(plain(container.querySelector('.address-finder__street')?.textContent)).toContain('Beach, Oldport, Shire');
    // Few at first: any other can be typed.
    expect(rows()).toEqual(['21000-001', '12More than one postcode', ...[120, 121, 122, 123, 124, 125].map(n => `${n}1000-002`)]);
    expect(status()).toContain('60 numbers to choose from.');
    expect(status()).toContain('Not in the list? Type the number anyway.');
    expect(container.querySelector('ul[aria-label]')?.getAttribute('aria-label')?.replace(/[\u2068\u2069]/g, '')).toBe('Numbers in Rua São Bento');
    expect(plain(container.querySelector('.address-finder__source')?.textContent)).toBe('Places: Example Survey');
    await click('Show more (8 of 60)');
    expect(rows()).toHaveLength(50);
    await click('Show more (50 of 60)');
    expect(rows()).toHaveLength(60);
    await type(NUMBER, '120');
    expect(questions.at(-1)).toEqual({step: 'number', under: 'Rua São Bento', text: '120', skip: 0});
    await click('1201000-002');
    expect(filled.at(-1)).toEqual({line1: 'Rua São Bento 120', postcode: '1000-002', locality: 'Oldport', region: 'Shire', country: 'PT'});
    expect(status()).toBe('Filled in, with the postcode from the list. Check it with the customer before you go on.');
    // The list knew it all, so nothing was sent.
    expect(suggested).toEqual([]);
  });

  it('keeps the floor typed after a number that is picked', async () => {
    await toStreet('Rua São Bento');
    await type(NUMBER, '120, 2.º D');
    expect(rows()).toEqual(['1201000-002']);
    await click('1201000-002');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento 120', floor: '2.º', unit: 'D', postcode: '1000-002'});
  });

  it('takes a number that is not in the list, with the one postcode of the street', async () => {
    await toStreet('Rua Castelo');
    await type(NUMBER, '4');
    await wait(250);
    expect(status()).toContain('4 is not in the list. Check the number with the customer.');
    expect(rows()).toEqual(['Use number 4Rua Castelo 4, 1000-003 Oldport']);
    await click('Use number 4Rua Castelo 4, 1000-003 Oldport');
    expect(filled.at(-1)).toEqual({line1: 'Rua Castelo 4', postcode: '1000-003', locality: 'Oldport', region: 'Shire', country: 'PT'});
    expect(suggested).toEqual([]);
  });

  it('takes no number at all, and drops the floor typed with one', async () => {
    await toStreet('Rua Castelo');
    await type(NUMBER, '4, 2.º D');
    await click('There is no number');
    expect(filled.at(-1)).toEqual({line1: 'Rua Castelo', postcode: '1000-003', locality: 'Oldport', region: 'Shire', country: 'PT'});
    await toStreet('Rua São Bento');
    await click('There is no number');
    expect(rows().slice(0, 2)).toEqual(mill);
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento', postcode: ''});
  });

  it('asks which postcode it is where a number has several, and never picks one', async () => {
    await toStreet('Rua São Bento');
    await click('12More than one postcode');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento 12', postcode: ''});
    expect(rows()).toEqual([...mill, 'Leave the postcode emptyIf it is not here, or nobody knows it']);
    expect(status()).toContain('Ask the customer which postcode is theirs, and pick it.');
    expect(document.activeElement).toBe(container.querySelector('[role="status"]'));
    await click('1000-002');
    expect(filled.at(-1)).toEqual({line1: 'Rua São Bento 12', postcode: '1000-002', locality: 'Oldport', region: 'Shire', country: 'PT'});
    await toStreet('Rua São Bento');
    await click('12More than one postcode');
    await click('Leave the postcode emptyIf it is not here, or nobody knows it');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento 12', postcode: ''});
    expect(status()).toContain('postcode');
  });

  it('never takes two numbers for one', async () => {
    answers['number:Rua Castelo'] = [door('Rua Castelo', '24', '1000-003'), door('Rua Castelo', '12 A', '1000-003')];
    list = question => question.step === 'number' ? {rows: answers['number:Rua Castelo'] ?? [], total: 2} : fromLists(question);
    await toStreet('Rua Castelo');
    await type(NUMBER, '2-4');
    expect(status()).toContain('2-4 is not in the list.');
    expect(rows()[0]).toBe('Use number 2-4Rua Castelo 2-4, 1000-003 Oldport');
    await act(async () => { labelled(NUMBER).dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true})); });
    // Nothing is picked: the address has what was typed.
    expect(labelled(NUMBER).value).toBe('2-4');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua Castelo 2-4', postcode: ''});
    for (const same of ['12A', '12-a', '12 a']) {
      await type(NUMBER, same);
      expect(rows()[0]).toBe('241000-003');
    }
    const street = listedStreet(listed({street: 'Rua Castelo', postcodes: ['1000-003']}), 'id');
    const answer = {line1: '', street: 'Rua Castelo', number: '24', postcode: '1000-003', locality: 'Oldport', region: '', country: 'PT'};
    expect([isListedPostcode(answer, street, '2-4'), isListedPostcode({...answer, number: '2-4'}, street, '24'), isListedPostcode({...answer, number: '12-A'}, street, '12a')]).toEqual([false, false, true]);
  });

  it('keeps the letter of a door that is also a joining word', () => {
    const street = listedStreet(listed({street: 'Rua São Bento', postcodes: mill}), 'id');
    const exact = (line: string, number: string) => numberSuggestions([{title: line, subtitle: 'Oldport'}], street, number).exact.length;
    expect([exact('Rua de São Bento 12 E', '12 E'), exact('Rua de São Bento 12 E', '12'), exact('Rua São Bento 12', '12')]).toEqual([1, 0, 1]);
    const block = listedStreet(listed({street: 'Rua do Bloco E', postcodes: mill}), 'id');
    expect([isOnStreet('Rua Bloco E', block.place.street, 'PT', true), isOnStreet('Rua do Bloco', block.place.street, 'PT', true), isOnStreet('Rua Bloco 12', block.place.street, 'PT', true)]).toEqual([true, false, false]);
    expect(isOnStreet('Rua dos Santos e Silva', 'Rua Santos Silva', 'PT', true)).toBe(true);
  });

  it('keeps the focus while postcodes are shortened, read on and asked again', async () => {
    const many = Array.from({length: 60}, (_, n) => code(`1000-${100 + n}`));
    list = question => {
      if (question.step !== 'postcode') return fromLists(question);
      const fit = many.filter(row => row.title.startsWith(question.text));
      return {rows: fit.slice(question.skip, question.skip + 50), total: fit.length};
    };
    await toStreet('Rua São Bento');
    await click('12More than one postcode');
    await act(async () => labelled('Postcode').focus());
    await type('Postcode', '1000-15');
    await type('Postcode', '1000-159');
    expect(rows()).toHaveLength(2);
    await type('Postcode', '');
    expect(document.activeElement).toBe(labelled('Postcode'));
    await click('Show more (50 of 60)');
    expect(plain(document.activeElement?.textContent)).toBe('1000-150');
    const works = list;
    list = question => question.step === 'postcode' ? new Error('down') : fromLists(question);
    await type('Postcode', '1000-1');
    list = works;
    await click('Try again');
    expect(document.activeElement).toBe(container.querySelector('[role="status"]'));
  });

  it('shows the field that shortens the postcodes until they are left', async () => {
    let few = false;
    list = question => {
      if (question.step !== 'postcode') return fromLists(question);
      const all = Array.from({length: few ? 2 : 9}, (_, n) => code(`1000-10${n}`));
      return {rows: all, total: all.length};
    };
    await toStreet('Rua São Bento');
    await click('12More than one postcode');
    await act(async () => labelled('Postcode').focus());
    few = true;
    await type('Postcode', '1');
    await type('Postcode', '');
    expect(document.activeElement).toBe(labelled('Postcode'));
  });

  it('goes back from the postcodes to the number, and the address with it', async () => {
    await toStreet('Rua São Bento');
    await click('12More than one postcode');
    await click('Change');
    expect(document.activeElement).toBe(labelled(NUMBER));
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento', postcode: ''});
  });

  it('keeps the postcode the member looked for, when it is one of the street’s', async () => {
    suggestion = {title: '1000-002', subtitle: 'Oldport'};
    found = () => ({line1: '', street: '', number: '', postcode: '1000-002', locality: 'Oldport', region: '', country: 'PT'});
    await show();
    await type(FIND, '1000-002');
    await wait(250);
    await click('1000-002Oldport');
    await wait(150);
    await click('Beach');
    await click('Rua São Bento');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento', postcode: '1000-002'});
    await click('12More than one postcode');
    await click('Change');
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento', postcode: '1000-002'});
  });

  it('asks the maps for another number only where the street has several postcodes, and believes one of those', async () => {
    await toStreet('Rua São Bento');
    await type(NUMBER, '4');
    await wait(250);
    expect(suggested).toEqual(['Rua São Bento 4, Oldport, Shire']);
    expect(rows()).toEqual(['Use number 4Choose its postcode next', 'Rua de São Bento 4Oldport, 1000-002']);
    await click('Rua de São Bento 4Oldport, 1000-002');
    // The list's own writing of the street stays.
    expect(filled.at(-1)).toMatchObject({line1: 'Rua São Bento 4', postcode: '1000-002'});
    const answer = found('') as FoundPlace;
    const street = listedStreet(listed({street: 'Rua São Bento', postcodes: mill}), 'id');
    expect(isListedPostcode(answer, street, '4')).toBe(true);
    for (const wrong of [{postcode: '1000-003'}, {number: '5'}, {street: 'Rua São Pedro'}, {street: 'Travessa de São Bento'}]) expect(isListedPostcode({...answer, ...wrong}, street, '4')).toBe(false);
    // One word is not a street's name: nothing is passed over in it.
    const e = listedStreet(listed({street: 'Rua E', postcodes: mill}), 'id');
    expect(isListedPostcode({...answer, street: 'Rua'}, e, '4')).toBe(false);
    // What stands after the beginning of a postcode is not always a space.
    const begins = listedStreet({...listed({street: 'Rua E', district: '1000'}), postcodes: undefined});
    expect([isInDistrict('1000-002', begins), isInDistrict('10001-02', begins)]).toEqual([true, false]);
    // A list without numbers compares as before.
    const plainStreet = listedStreet({...listed({street: 'Rua São Bento', district: '1000'}), area: undefined});
    expect(isListedPostcode(answer, plainStreet, '4')).toBe(false);
  });

  it('asks nobody and assumes nothing where the town has another street of the name', async () => {
    await toStreet('Rua Nova');
    await type(NUMBER, '9');
    await wait(250);
    expect(suggested).toEqual([]);
    await click('Use number 9Choose its postcode next');
    expect(rows().slice(0, 2)).toEqual(['1000-004Beach', '1000-005North End']);
    expect(filled.at(-1)).toMatchObject({line1: 'Rua Nova 9', postcode: ''});
    const one = listed({street: 'Rua Nova', postcodes: ['1000-004']});
    expect([onlyPostcode(listedStreet(one, 'id')), onlyPostcode(listedStreet({...one, twice: true}, 'id')), onlyPostcode(listedStreet({...one, shared: true}, 'id'))]).toEqual(['1000-004', '', '']);
  });

  it('shows a few streets first, so that “no street” is in sight', async () => {
    list = question => question.step !== 'street' ? fromLists(question) : (() => {
      const all = Array.from({length: 60}, (_, n) => road(`Rua ${n}`, ['1000-001'])).filter(row => row.title.includes(question.text));
      return {rows: all.slice(question.skip, question.skip + 50), total: all.length};
    })();
    await toBeach();
    expect(rows()).toHaveLength(8);
    expect(button('The address has no street')).toBeTruthy();
    await click('Show more (8 of 60)');
    expect(document.activeElement?.textContent).toContain('Rua 8');
    expect(rows()).toHaveLength(50);
    await click('Show more (50 of 60)');
    expect(rows()).toHaveLength(60);
    await click('Oldport');
    await click('North End');
    expect(rows()).toHaveLength(8);
  });

  it('tells the maps what a street’s postcodes begin with only when they all do', () => {
    const street = (postcodes: string[]) => askedPlace(listedStreet(listed({street: 'Rua Nova', region: '', district: '1000', shared: true, postcodes}), 'id')).locality;
    expect([street(['1000-001', '1000-002']), street(['1000-001', '1250-002'])]).toEqual(['Oldport 1000', 'Oldport']);
  });

  it('takes an address without a street, with a postcode of the place', async () => {
    state = alone;
    await toBeach();
    // Even when what is typed fits no street.
    await type('Street in Beach', 'zzz');
    await click('The address has no street');
    expect(questions.at(-1)).toEqual({step: 'postcode', under: 'Beach', text: '', skip: 0});
    const house = labelled('Name of the house or place');
    expect(document.activeElement).toBe(house);
    await type('Name of the house or place', 'Quinta Velha');
    expect(filled.at(-1)).toMatchObject({line1: 'Quinta Velha'});
    await type('Postcode', '1000-018');
    expect(rows()).toHaveLength(2);
    await click('1000-018');
    expect(filled.at(-1)).toEqual({line1: 'Quinta Velha', postcode: '1000-018', locality: 'Oldport', region: 'Shire', country: 'PT'});
    await toBeach();
    await type('Street in Beach', 'zzz');
    await click('The address has no street');
    await click('Leave the postcode emptyIf it is not here, or nobody knows it');
    expect(filled.at(-1)).toMatchObject({postcode: '', locality: 'Oldport', region: 'Shire'});
  });

  it('leaves a first line that is the member’s own alone', async () => {
    await toStreet('Rua São Bento');
    const before = filled.length;
    await act(async () => rewrite({line1: 'My own line'}));
    await click('21000-001');
    expect(status()).toContain('You changed the first address line');
    expect(filled).toHaveLength(before);
  });

  it('works with no maps, says what failed, and asks again', async () => {
    state = alone;
    await toStreet('Rua São Bento');
    list = question => question.step === 'number' ? new Error('down') : fromLists(question);
    await type(NUMBER, '120');
    expect(container.querySelector('[role="status"]')?.getAttribute('data-tone')).toBe('danger');
    expect(status()).toContain('The list of places could not be read.');
    // The number can still be used as typed.
    expect(rows()).toEqual(['Use number 120Choose its postcode next']);
    list = fromLists;
    await click('Try again');
    await wait(130);
    expect(rows()).toEqual(['1201000-002']);
    list = question => question.step === 'postcode' ? new Error('down') : fromLists(question);
    await type(NUMBER, '12');
    await click('12More than one postcode');
    expect(rows()).toEqual(['Leave the postcode emptyIf it is not here, or nobody knows it']);
    expect(container.querySelector('[role="status"]')?.getAttribute('data-tone')).toBe('danger');
    list = fromLists;
    await click('Try again');
    await wait(10);
    expect(rows()).toHaveLength(3);
  });

  it('starts again when the list is another by now', async () => {
    await toStreet('Rua São Bento');
    list = () => new AddressLookupError('list_changed');
    await type(NUMBER, '120');
    expect(labelled(FIND)).toBeTruthy();
    expect(container.querySelector('.address-finder__street')).toBeNull();
  });

  it('picks the very number with the Enter key, however its letter is written', async () => {
    answers['number:Rua Castelo'] = [door('Rua Castelo', '7A', '1000-003')];
    list = question => question.step === 'number' ? {rows: answers['number:Rua Castelo'] ?? [], total: 1} : fromLists(question);
    await toStreet('Rua Castelo');
    await type(NUMBER, '7 a');
    expect(rows()).toEqual(['7A1000-003']);
    await act(async () => { labelled(NUMBER).dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true, cancelable: true})); });
    expect(filled.at(-1)).toMatchObject({line1: 'Rua Castelo 7A', postcode: '1000-003'});
  });
});

describe('what the shell answers of numbers and postcodes', () => {
  it('is read as untrusted data', async () => {
    const row = {title: '2', id: 'v-d1.2', leadsTo: 'postcode', place: {street: 'Rua Nova', number: '2', postcode: '', area: 'Beach', country: 'PT', postcodes: ['1000-001', 7, '']}, foundBy: 'Old', kind: 'parish'};
    const [read] = placeRowsFrom({rows: [row], total: 1}).rows;
    expect(read).toMatchObject({leads: {id: 'v-d1.2', step: 'postcode'}, foundBy: 'Old', kind: 'parish', place: {number: '2', area: 'Beach', postcodes: ['1000-001']}});
    expect(read?.place).not.toHaveProperty('postcode');
    expect(placeRowsFrom({rows: [{...row, kind: 'planet'}]}).rows[0]).not.toHaveProperty('kind');
    // A number with no address, or an address with neither street nor postcode, says nothing.
    expect(placeRowsFrom({rows: [{...row, place: null}, {...row, id: null, place: {street: '', postcode: ''}}]}).rows).toEqual([]);
    const reads = async (steps: string[], more = {}) => (await createAddressLookupClient((async () => new Response(JSON.stringify({available: false, lists: {...lists, steps, ...more}}))) as typeof fetch).state()).lists;
    expect(await reads(lists.steps, {areas: 'parish'})).toEqual(lists);
    expect(await reads(['town', 'street', 'postcode'])).toBeUndefined();
    expect(await reads(['number'])).toBeUndefined();
    expect((await reads(['town', 'area', 'street']))).not.toHaveProperty('parishes');
  });
});
