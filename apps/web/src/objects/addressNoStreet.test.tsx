// @vitest-environment happy-dom
// An address without a street also keeps the area it is in, on its second line (ADR 0046 §4.5).
import {IDBFactory} from 'fake-indexeddb';
import {act, useState} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {deriveWorkspaceKey, importBrowserKey} from '../drafts/crypto';
import {BrowserDraftDatabase} from '../drafts/browserStore';
import {DraftsContext, type DraftRuntime} from '../drafts/runtime';
import {activeText, LanguageProvider, loadMessages, type MessageId} from '../i18n';
import {AddressFinder, AddressLookupContext} from '../workspace/AddressFinder';
import {AddressLookupError, type AddressLookupState, type FoundPlace, type ListedPlace, type PlaceQuestion, type PlaceRow, type PlaceRows} from '../workspace/addressLookup';
import {addressApiValue, addressText, directionsTarget, draftPart, mapsDirectionsUrl, withTypedPart} from './address';
import {createFixtureObjectsClient, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {withFoundAddress} from './foundAddress';
import {guidedCreatesFromApi, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {RecordForm} from './ObjectPages';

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
  'street:Lone': [{...said, title: 'Rua Alta', leads: {id: 'alta', step: 'number'}, place: listed({street: 'Rua Alta', locality: 'Lone', area: 'Hill', postcodes: ['2000-002']})}],
  'postcode:Beach': [code('1000-010', 'Beach'), code('1000-020', 'North End')],
  'postcode:North End': [code('1000-020', 'North End')],
  'postcode:Oldport': [code('1000-010', 'Beach'), code('1000-020', 'North End'), code('1000-030', 'Oldport')],
  'postcode:Lone': [code('2000-001', 'Hill', {locality: 'Lone'})],
};
const list = async ({step, under, text}: PlaceQuestion): Promise<PlaceRows> => {
  const rows = (answers[`${step}:${under}`] ?? answers[step] ?? []).filter(row => row.title.toLowerCase().includes(text.toLowerCase()) || row.foundBy?.toLowerCase().includes(text.toLowerCase()));
  return {rows, total: rows.length};
};
/** The place the maps answer with; `null` where there are none to ask. */
let mapped: FoundPlace | null;
const client = {
  state: async () => mapped ? {...state, available: true, on: true, provider: 'Example Maps'} : state,
  suggest: async () => mapped ? [{title: mapped.locality, subtitle: 'On the maps'}] : [],
  place: async () => mapped, list,
};

let container: HTMLDivElement;
let root: Root;
let draft: unknown;
let write: (next: unknown) => void;

const plain = (text: string | null | undefined) => (text ?? '').replace(/[⁨⁩]/g, '');
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
/** The page's own words, in the language it is shown in. */
const say = (id: MessageId, values?: Record<string, string>) => plain(activeText(id, values));
const field = (name: string) => {
  const label = [...document.querySelectorAll('label')].find(item => plain(item.textContent) === name);
  const input = label && document.getElementById(label.htmlFor);
  if (!(input instanceof HTMLInputElement)) throw new Error(`no field ${name} in ${plain(document.body.textContent)}`);
  return input;
};
const type = async (name: string, value: string) => {
  const input = field(name);
  await act(async () => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), 'value')?.set?.call(input, value); input.dispatchEvent(new Event('input', {bubbles: true})); });
  await wait(130);
};
/** Presses the button or row that begins with `name`. */
const press = async (name: string) => {
  const found = [...document.querySelectorAll('button')].find(item => plain(item.textContent).startsWith(name));
  if (!found) throw new Error(`no button ${name} in ${plain(document.body.textContent)}`);
  await act(async () => found.click());
  await wait(10);
};
const status = () => plain(document.querySelector('.address-finder [role="status"]')?.textContent);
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
  mapped = null;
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

  it('leaves a second line the member emptied empty until another place is picked', async () => {
    await noStreet('Oldport', 'Beach');
    await typeInto('line2', '');
    await press(say('address_lookup.number.change'));
    await press(say('address_lookup.steps.no_street'));
    expect(part('line2')).toBe('');
    await press('1000-010');
    expect(part('line2')).toBe('');
    await noStreet('Oldport', 'North End');
    expect(part('line2')).toBe('North End');
    await press('1000-020');
    // Emptied once the place is picked, before “no street” is.
    await find('old', 'Oldport', 'Beach');
    await typeInto('line2', '');
    await press(say('address_lookup.steps.no_street'));
    expect(part('line2')).toBe('');
    await press('1000-010');
    // And where no parish was picked, so that only the postcode says it.
    await noStreet('Oldport', say('address_lookup.steps.all_of', {place: 'Oldport'}));
    await typeInto('line2', 'By the well');
    await typeInto('line2', '');
    await press('1000-020');
    expect(part('line2')).toBe('');
  });

  it('takes the parish from the postcode of a town the maps found from the parish step', async () => {
    mapped = {line1: 'Lone', street: '', number: '', postcode: '', locality: 'Lone', region: '', country: 'PT'};
    await act(async () => root.render(null));
    const messages = await loadMessages(language);
    await act(async () => root.render(<LanguageProvider initial={{language, messages}} preferred={[language]}><AddressLookupContext.Provider value={{client}}><Box /></AddressLookupContext.Provider></LanguageProvider>));
    await wait(0);
    await find('old', 'Oldport');
    await type(say('address_lookup.steps.parish', {place: 'Oldport'}), 'lonely');
    await press(say('address_lookup.steps.maps_in', {text: 'lonely', place: 'Oldport'}));
    await wait(250);
    await press('Lone');
    await wait(20);
    await press(say('address_lookup.steps.no_street'));
    // The town is no parish.
    expect(part('line2')).toBe('');
    await press('2000-001');
    expect([part('line2'), part('locality')]).toEqual(['Hill', 'Lone']);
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

  it('keeps the town when no row shown says it and the postcode is left empty', async () => {
    const without = async (rows: string[], codes: PlaceRow[]) => {
      const [under] = rows.slice(-1);
      const before = answers[`postcode:${under}`] ?? [];
      // So many that they can be shortened.
      answers[`postcode:${under}`] = Array.from({length: 60}, (_, n) => ({...codes[0], title: `7000-${100 + n}`}) as PlaceRow);
      try {
        await find(rows[0] ?? '', ...rows);
        await type(say('address_lookup.steps.street', {place: under ?? ''}), 'zzz');
        await press(say('address_lookup.steps.no_street'));
        await house('Casa Velha');
        await type(say('address_lookup.steps.postcode'), '9999');
        await press(say('address_lookup.steps.no_postcode'));
        return [part('line1'), part('line2'), part('locality'), part('postcode')];
      } finally {
        answers[`postcode:${under}`] = before;
      }
    };
    expect(await without(['Oldport', 'Beach'], [code('', 'Beach')])).toEqual(['Casa Velha', 'Beach', 'Oldport', '']);
    expect(await without(['Lone'], [code('', 'Hill', {locality: 'Lone'})])).toEqual(['Casa Velha', '', 'Lone', '']);
    // A parish found in the first box.
    expect(await without(['Beach'], [code('', 'Beach')])).toEqual(['Casa Velha', 'Beach', 'Oldport', '']);
  });

  describe('while the list is asked for the town', () => {
    const own = client.list;
    let answer: () => void;
    let change: () => void;
    beforeEach(() => {
      client.list = async question => {
        if (question.text === 'zzz') await new Promise<void>((_, reject) => { change = () => reject(new AddressLookupError('list_changed')); });
        if (question.step === 'postcode') await new Promise<void>(resolve => { answer = resolve; });
        const {rows, total} = await own(question);
        // A street that is only near does not say the town.
        return question.step === 'street' ? {rows: rows.map(row => ({...row, near: true})), total} : {rows, total};
      };
    });
    afterEach(() => { client.list = own; });

    it('lets a street picked meanwhile stand', async () => {
      await find('old', 'Oldport', 'Beach');
      await press(say('address_lookup.steps.no_street'));
      await press('Rua Castelo');
      await act(async () => answer());
      await wait(10);
      expect(part('line1')).toBe('Rua Castelo');
      expect(field(say('address_lookup.number.label'))).toBeTruthy();
    });

    it('starts again when the list has changed meanwhile', async () => {
      await find('old', 'Oldport', 'Beach');
      await type(say('address_lookup.steps.street', {place: 'Beach'}), 'zzz');
      await press(say('address_lookup.steps.no_street'));
      await act(async () => change());
      await wait(10);
      expect(status()).toContain(say('address_lookup.steps.changed'));
      await act(async () => answer());
      await wait(10);
      expect(status()).toContain(say('address_lookup.steps.changed'));
      expect(part('locality')).toBe('');
    });
  });

  it('keeps the town picked when the list says no more of it', async () => {
    const own = answers['postcode:Beach'];
    answers['postcode:Beach'] = [];
    try {
      await find('old', 'Oldport', 'Beach');
      await type(say('address_lookup.steps.street', {place: 'Beach'}), 'zzz');
      await press(say('address_lookup.steps.no_street'));
      expect([part('line2'), part('locality')]).toEqual(['Beach', 'Oldport']);
      await press(say('address_lookup.steps.no_postcode'));
      // A parish found in the first box is no town.
      await find('beach', 'Beach');
      await type(say('address_lookup.steps.street', {place: 'Beach'}), 'zzz');
      await press(say('address_lookup.steps.no_street'));
      expect([part('line2'), part('locality')]).toEqual(['Beach', '']);
    } finally {
      answers['postcode:Beach'] = own ?? [];
    }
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

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};
const described = (apiName: string, label: string, key: string): ObjectDescription => ({apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields: [{apiName: key, label: 'Address', description: null, type: 'address', origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1} satisfies ObjectField]});
const site = described('ex.places:site', 'Site', 'ex.places:address');
const request = described('ex.service:request', 'Request', 'ex.service:address');
const record = (values: Record<string, unknown> = {}): ObjectRecord => ({id: 'r1', name: 'Home', owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 3, isDeleted: false, archivedAt: null, values, related: {}});
const journey = (where: Record<string, unknown>) => guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [{name: 'where', title: 'Where is the work?', ...where}, {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']}],
}])[0] as GuidedCreate;
const objects: ObjectsClient = {...createFixtureObjectsClient(), describe: async name => name === site.apiName ? site : request, listRecords: async () => ({records: [], nextCursor: null}), search: async () => []};
/** What a part of the address holds in the form. */
const shown = (key: 'line1' | 'line2' | 'locality') => document.querySelector<HTMLInputElement>(`input[name="${key}"]`)?.value;
const typeShown = async (key: 'line2' | 'locality', value: string) => {
  const input = document.querySelector<HTMLInputElement>(`input[name="${key}"]`);
  await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value); input?.dispatchEvent(new Event('input', {bubbles: true})); });
  await wait(0);
};
const inLone = async () => { await find('lone', 'Lone'); await press(say('address_lookup.steps.no_street')); };

describe.each([
  ['the place step', journey({kind: 'place', object: 'ex.places:site', address_field: 'ex.places:address', can_create: true})],
  ['a step that asks the record’s own address', journey({kind: 'fields', fields: ['ex.service:address'], fallback: true})],
])('the parish in a guided create, %s', (_, which) => {
  let runtime: DraftRuntime;
  const open = async () => {
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><AddressLookupContext.Provider value={{client}}><GuidedCreateModal client={objects} guided={which} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></AddressLookupContext.Provider></DraftsContext.Provider>));
    await wait(50);
  };
  const inBeach = async () => { await noStreet('Oldport', 'Beach'); await house('Casa da Eira'); await press('1000-010'); };
  const next = async () => { if (which.steps[0]?.kind === 'place') await type('Site name', 'Home'); await press('Next'); expect(plain(document.body.textContent)).toContain("What's needed?"); };
  const closeAndContinue = async (change: (guided: Record<string, unknown>) => void = () => undefined) => {
    await act(async () => document.querySelector<HTMLButtonElement>('.ui-modal__close')?.click());
    await wait(100);
    await press('Keep draft');
    if (runtime.status !== 'ready') throw new Error('no drafts');
    const [kept] = await runtime.store.list();
    if (!kept?.document.guided) throw new Error('no draft kept');
    change(kept.document.guided as unknown as Record<string, unknown>);
    const {store} = runtime;
    // The store as it is, with the draft as an app may have left it.
    runtime = {...runtime, store: new Proxy(store, {get: (target, key) => key === 'list' ? async () => [kept] : typeof Reflect.get(target, key) === 'function' ? (Reflect.get(target, key) as (...args: unknown[]) => unknown).bind(target) : Reflect.get(target, key)})};
    await act(async () => root.unmount());
    root = createRoot(container);
    await open();
    await press('Continue');
    await wait(50);
  };

  beforeEach(async () => {
    const [workspace, member] = ['018f0000-0000-7000-8000-000000000001', '018f0000-0000-7000-8000-000000000101'];
    const contribution = {store: 'browser' as const, expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576};
    const key = await deriveWorkspaceKey(await importBrowserKey(new Uint8Array(32).fill(7)), workspace);
    runtime = {status: 'ready', store: await new BrowserDraftDatabase(new IDBFactory()).store(member, workspace, key, contribution, 'tab-a'), contribution, member, workspace};
    await open();
  });

  it('is still the app’s own after Next and Back', async () => {
    await inBeach();
    await next();
    await press('Back');
    expect(shown('line2')).toBe('Beach');
    await inLone();
    expect([shown('line2'), shown('locality')]).toEqual(['', 'Lone']);
    await press('2000-001');
    expect([shown('line2'), shown('locality')]).toEqual(['Hill', 'Lone']);
    expect(status()).not.toContain('Hill');
  });

  it('is still the app’s own in a draft that is continued', async () => {
    await inBeach();
    await closeAndContinue();
    expect(shown('line2')).toBe('Beach');
    await inLone();
    expect([shown('line2'), shown('locality')]).toEqual(['', 'Lone']);
  });

  it('stays empty for that place after Next and Back, once the member emptied it', async () => {
    await inBeach();
    await typeShown('line2', '');
    await next();
    await press('Back');
    await noStreet('Oldport', 'Beach');
    expect(shown('line2')).toBe('');
    await noStreetElsewhere();
    expect(shown('line2')).toBe('North End');
  });
  const noStreetElsewhere = async () => { await press('Oldport'); await press('North End'); await press(say('address_lookup.steps.no_street')); };

  it('opens a draft from before it was kept, or a damaged one, and takes the line for the member’s', async () => {
    await inBeach();
    await closeAndContinue(guided => { delete guided.areas; });
    expect([shown('line1'), shown('line2')]).toEqual(['Casa da Eira', 'Beach']);
    await closeAndContinue(guided => { guided.areas = {a: null, b: {area: 7, place: '', emptied: ''}}; });
    expect([shown('line1'), shown('line2')]).toEqual(['Casa da Eira', 'Beach']);
    await inLone();
    expect(shown('line2')).toBe('Beach');
    expect(status()).toContain('The second line still says “Beach”. Check it.');
  });

  it('is never the app’s own once the member typed there', async () => {
    await inBeach();
    await typeShown('line2', 'By the well');
    await next();
    await press('Back');
    await inLone();
    expect(shown('line2')).toBe('By the well');
  });
});

describe.each(['en', 'pt-PT'])('a second line kept from an address in another town, in %s', language => {
  const old = {line1: 'Casa da Eira', line2: 'Beach', postcode: '1000-010', locality: 'Oldport', country: 'PT'};
  const edit = async (address: Record<string, string>) => {
    const messages = await loadMessages(language);
    await act(async () => root.render(<LanguageProvider initial={{language, messages}} preferred={[language]}><AddressLookupContext.Provider value={{client}}><RecordForm client={objects} object={site} record={record({'ex.places:address': address})} onCancel={() => undefined} onSaved={() => undefined} /></AddressLookupContext.Provider></LanguageProvider>));
    await wait(20);
  };
  const STILL = language === 'en' ? 'The second line still says “Beach”. Check it.' : 'A segunda linha ainda diz “Beach”. Confirme-a.';

  it('is left as it is, and the status says so until it is changed', async () => {
    await edit(old);
    await inLone();
    expect(shown('line2')).toBe('Beach');
    // It is announced: the status is a live region.
    expect(status()).toContain(STILL);
    await house('Casa Nova');
    expect(status()).toContain(STILL);
    await press('2000-001');
    expect([shown('line2'), shown('locality')]).toEqual(['Beach', 'Lone']);
    expect(status()).toContain(STILL);
    await typeShown('line2', 'Hill');
    expect(status()).not.toContain('Hill');
    expect(status()).not.toContain('Beach');
  });

  it('says it of an address the maps found in any country', async () => {
    mapped = {line1: '3 Mill Lane', street: 'Mill Lane', number: '3', postcode: 'OP1 4NZ', locality: 'Farport', region: '', country: 'GB'};
    await edit({...old, country: 'GB'});
    await type(say('address_lookup.find.label'), 'mill lane 3');
    await wait(250);
    await press('Farport');
    await wait(20);
    expect([shown('line1'), shown('line2'), shown('locality')]).toEqual(['3 Mill Lane', 'Beach', 'Farport']);
    expect(status()).toContain(STILL);
  });

  it('says it while a street waits for its number', async () => {
    mapped = {line1: 'Mill Lane', street: 'Mill Lane', number: '', postcode: '', locality: 'Farport', region: '', country: 'GB'};
    await edit({...old, country: 'GB'});
    await type(say('address_lookup.find.label'), 'mill lane');
    await wait(250);
    await press('Farport');
    await wait(20);
    await type(say('address_lookup.number.label'), '3');
    expect(status()).toContain(STILL);
  });

  it('says nothing of a second line the member emptied', async () => {
    await edit({...old, locality: 'Lone', postcode: '2000-001'});
    await find('old', 'Oldport', 'North End');
    await typeShown('line2', '');
    await press(say('address_lookup.steps.no_street'));
    expect([shown('line2'), shown('locality')]).toEqual(['', 'Oldport']);
    expect(status()).not.toContain(STILL.slice(0, 15));
    await press('1000-020');
    expect([shown('line2'), shown('locality')]).toEqual(['', 'Oldport']);
    expect(status()).not.toContain(STILL.slice(0, 15));
  });

  it.each([['the town is the same', {...old, locality: 'OLDPORT'}, 'Beach'], ['there is no second line', {...old, line2: '', locality: 'Farport'}, 'North End'], ['there was no town', {line1: 'x', line2: 'Beach', country: 'PT'}, 'Beach']])('says nothing where %s', async (_, address, after) => {
    await edit(address as Record<string, string>);
    // At first no street says the town.
    await find('old', 'Oldport', 'North End');
    await type(say('address_lookup.steps.street', {place: 'North End'}), 'zzz');
    await press(say('address_lookup.steps.no_street'));
    expect(shown('line2')).toBe(after);
    expect(status()).not.toContain(STILL.slice(0, 15));
    await press('1000-020');
    expect(status()).not.toContain(STILL.slice(0, 15));
  });
});
