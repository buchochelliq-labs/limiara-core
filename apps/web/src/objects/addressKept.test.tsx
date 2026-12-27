// @vitest-environment happy-dom
import {IDBFactory} from 'fake-indexeddb';
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {deriveWorkspaceKey, importBrowserKey} from '../drafts/crypto';
import {BrowserDraftDatabase} from '../drafts/browserStore';
import {DraftsContext, type DraftRuntime} from '../drafts/runtime';
import {AddressLookupContext} from '../workspace/AddressFinder';
import type {AddressLookupState, AddressSuggestion, FoundPlace} from '../workspace/addressLookup';
import {draftPart, withDraftPart} from './address';
import {withFoundAddress} from './foundAddress';
import {AddressInput} from './AddressField';
import {createFixtureObjectsClient, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {guidedCreatesFromApi, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {RecordForm, RecordModal} from './ObjectPages';

/** What the address box shows is what Next and Save use: a street picked, and a number typed with nothing tapped (ADR 0046 §4.3). */
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};
const field = (apiName: string, label: string, type: ObjectField['type']): ObjectField => ({apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1});
const object = (apiName: string, label: string, fields: ObjectField[]): ObjectDescription => ({apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields});
const record = (values: Record<string, unknown> = {}): ObjectRecord => ({id: 'r1', name: 'Home', owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 3, isDeleted: false, archivedAt: null, values, related: {}});
const site = object('ex.places:site', 'Site', [field('ex.places:address', 'Site address', 'address')]);
const request = object('ex.service:request', 'Request', [field('ex.service:address', 'Address', 'address')]);
const journey = (where: Record<string, unknown>) => guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [{name: 'where', title: 'Where is the work?', ...where}, {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']}],
}])[0] as GuidedCreate;
const place = journey({kind: 'place', object: 'ex.places:site', address_field: 'ex.places:address', can_create: true});
const own = journey({kind: 'fields', fields: ['ex.service:address'], fallback: true});

const garrett: FoundPlace = {line1: 'Rua Garrett', street: 'Rua Garrett', number: '', postcode: '1200-203', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};
const old = {line1: 'Old Road 1', line2: 'Back gate', postcode: '4000-001', locality: 'Porto', country: 'PT', building: 'Old House', unit: 'Esq', floor: '3.º'};
/** The street as picked, and the same with 73 typed. */
const street = {line1: 'Rua Garrett', postcode: '1200-203', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};
const typed = {line1: 'Rua Garrett 73', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};
const state: AddressLookupState = {available: true, on: true, provider: 'Example Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 200, minChars: 3};

let container: HTMLDivElement;
let root: Root;
let sent: Record<string, unknown>[];
let suggest: (text: string) => AddressSuggestion[];
let found: (text: string) => FoundPlace;
let closed: number;

const lookup = {client: {list: async () => ({rows: [], total: 0}), state: async () => state, suggest: async (text: string) => suggest(text), place: async (text: string) => found(text)}};
const objects = (): ObjectsClient => ({
  ...createFixtureObjectsClient(),
  describe: async apiName => apiName === site.apiName ? site : request,
  listRecords: async () => ({records: [], nextCursor: null}),
  search: async () => [],
  composite: async operations => { sent.push(...operations.map(operation => operation.values)); return operations.map(operation => ({reference: operation.reference, record: record()})); },
  createRecord: async (_, values) => { sent.push(values); return record(); },
  updateRecord: async (_, __, ___, values) => { sent.push(values); return record(); },
  runQuickAction: async (_, __, ___, ____, values) => { sent.push(values); return record(); },
});

const wait = (ms = 0) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const text = () => (document.body.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const input = (name: string) => {
  const label = [...document.querySelectorAll('label')].find(item => item.textContent?.startsWith(name));
  const control = label ? document.getElementById(label.htmlFor) : null;
  if (!(control instanceof HTMLInputElement)) throw new Error(`no input ${name}: ${text()}`);
  return control;
};
const type = async (name: string, value: string) => {
  const control = input(name);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set;
  await act(async () => { setter?.call(control, value); control.dispatchEvent(new Event('input', {bubbles: true})); });
};
const click = async (name: string) => {
  const found = [...document.querySelectorAll('button')].find(item => (item.textContent ?? '').replace(/[\u2068\u2069]/g, '') === name);
  if (!found) throw new Error(`no button ${name}: ${text()}`);
  await act(async () => { found.focus(); found.click(); });
  await wait();
};
const close = async () => { await act(async () => document.querySelector<HTMLButtonElement>('.ui-modal__close')?.click()); await wait(); };
const show = async (node: React.ReactNode) => { await act(async () => root.render(<AddressLookupContext.Provider value={lookup}>{node}</AddressLookupContext.Provider>)); await wait(); await wait(); };
const pickStreet = async () => { await type('Find the address', 'Rua Garrett'); await wait(250); await click('Rua GarrettLisboa, Portugal'); };
const guided = (which: GuidedCreate) => <GuidedCreateModal client={objects()} guided={which} onClose={() => { closed += 1; }} onFullForm={() => undefined} onNavigate={() => undefined} />;
const noop = () => undefined;

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  [sent, closed] = [[], 0];
  suggest = asked => /\d/.test(asked) ? [] : [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'}];
  found = () => garrett;
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });

describe.each([['the place step', place, 'ex.places:address'], ['a step that asks the record’s own address', own, 'ex.service:address']] as const)('guided create, %s', (_, which, name) => {
  const finish = async () => {
    // A new place has a name of its own.
    if (which === place) await type('Site name', 'Home');
    await click('Next');
    await type('Request name', 'Leak');
    await click('Next');
    await click('Create');
  };

  it('keeps the street picked when Next is tapped', async () => {
    await show(guided(which));
    await pickStreet();
    expect(input('Address line 1').value).toBe('Rua Garrett');
    // The number is still asked for, with the focus there.
    expect(document.activeElement).toBe(input('House number or name'));
    await finish();
    expect(sent[0]?.[name]).toEqual(street);
  });

  it('keeps the number typed when nothing is tapped, and says to check the postcode', async () => {
    await show(guided(which));
    await pickStreet();
    await type('House number or name', '73');
    await wait(250);
    expect(document.querySelector('.address-finder [role="status"]')?.textContent).toContain('add the postcode');
    await finish();
    expect(sent[0]?.[name]).toEqual(typed);
  });

  it('keeps it when Next is tapped before the suggestions come', async () => {
    await show(guided(which));
    await pickStreet();
    await type('House number or name', '73');
    await finish();
    expect(sent[0]?.[name]).toEqual(typed);
  });

  it('asks before it is closed', async () => {
    await show(guided(which));
    await pickStreet();
    await close();
    expect(closed).toBe(0);
    expect(text()).toContain('Close without creating anything?');
  });
});

describe('a guided create’s draft', () => {
  it('holds the street and the number typed', async () => {
    const workspace = '018f0000-0000-7000-8000-000000000001';
    const member = '018f0000-0000-7000-8000-000000000101';
    const contribution = {store: 'browser' as const, expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576};
    const key = await deriveWorkspaceKey(await importBrowserKey(new Uint8Array(32).fill(7)), workspace);
    const store = await new BrowserDraftDatabase(new IDBFactory()).store(member, workspace, key, contribution, 'tab-a');
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    await show(<DraftsContext.Provider value={runtime}>{guided(place)}</DraftsContext.Provider>);
    await wait(50);
    await pickStreet();
    await type('House number or name', '73');
    await close();
    await wait(100);
    expect(text()).toContain('Keep what you entered as a draft?');
    const [kept] = await store.list();
    const where = kept?.document.guided?.steps.where;
    expect(JSON.stringify(where)).toContain('Rua Garrett 73');
  });
});

describe('a record form', () => {
  it('creates with the street picked, and with the number typed', async () => {
    await show(<RecordForm client={objects()} object={site} onCancel={noop} onSaved={noop} />);
    await pickStreet();
    await click('Save');
    expect(sent[0]?.['ex.places:address']).toEqual(street);
    await type('House number or name', '73');
    await click('Save');
    expect(sent[1]?.['ex.places:address']).toEqual(typed);
  });

  it('replaces the old address on an edit, its door too', async () => {
    await show(<RecordForm client={objects()} object={site} record={record({'ex.places:address': old})} onCancel={noop} onSaved={noop} />);
    await pickStreet();
    await click('Save');
    expect(sent[0]?.['ex.places:address']).toEqual({...street, line2: 'Back gate'});
    await type('House number or name', '73');
    await click('Save');
    expect(sent[1]?.['ex.places:address']).toEqual({...typed, line2: 'Back gate'});
  });

  it('is the same for a quick action', async () => {
    await show(<RecordModal client={objects()} object={site} record={record({'ex.places:address': old})} only={['ex.places:address']} run="move" onClose={noop} onSaved={noop} onNavigate={noop} />);
    await pickStreet();
    await type('House number or name', '73');
    await click('Save');
    expect(sent[0]?.['ex.places:address']).toEqual({...typed, line2: 'Back gate'});
  });
});

describe('the number refines the street without undoing what the member typed below', () => {
  const open = async () => { await show(<RecordForm client={objects()} object={site} onCancel={noop} onSaved={noop} />); await pickStreet(); };
  const value = async () => { await click('Save'); return sent.at(-1)?.['ex.places:address']; };

  it('keeps a postcode and a flat typed there, and goes back to the street when the number is cleared', async () => {
    await open();
    await type('House number or name', '7');
    await type('Postcode', '1200-999');
    await type('Flat or unit', 'Loja');
    await type('House number or name', '73');
    expect(await value()).toEqual({...typed, postcode: '1200-999', unit: 'Loja'});
    await type('House number or name', '');
    await type('House number or name', '74');
    expect(await value()).toEqual({...typed, line1: 'Rua Garrett 74', postcode: '1200-999', unit: 'Loja'});
  });

  it('gives the street its postcode back when the number is cleared', async () => {
    await open();
    await type('House number or name', '73');
    await type('House number or name', '');
    expect(await value()).toEqual(street);
  });

  it('puts a floor and a flat typed after the number in their own boxes, and takes them out again', async () => {
    await open();
    await type('House number or name', '73 2.º Dto');
    expect(await value()).toEqual({...typed, floor: '2.º', unit: 'Dto'});
    await type('House number or name', '73');
    expect(await value()).toEqual(typed);
  });

  it('takes the postcode of a suggestion tapped, and keeps the door', async () => {
    suggest = asked => /\d/.test(asked) ? [{title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'}] : [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'}];
    found = asked => asked.includes('73') ? {...garrett, line1: 'Rua Garrett 73', number: '73', postcode: '1200-205'} : garrett;
    await open();
    await type('House number or name', '73 2.º Dto');
    await wait(250);
    await type('Building or house name', 'Aurora');
    // The address tapped has a postcode, which is the one meant.
    await type('Postcode', '1200-999');
    await click('Rua Garrett 73Lisboa, Portugal');
    expect(await value()).toEqual({...typed, postcode: '1200-205', floor: '2.º', unit: 'Dto', building: 'Aurora'});
  });

  it('leaves the address filled in after Change, and another street replaces it whole', async () => {
    await open();
    await type('House number or name', '73 2.º Dto');
    await click('Change');
    expect(await value()).toMatchObject({line1: 'Rua Garrett 73', floor: '2.º'});
    found = () => ({...garrett, line1: 'Rua Augusta', street: 'Rua Augusta', postcode: '1100-048'});
    await click('Rua GarrettLisboa, Portugal');
    expect(await value()).toEqual({...street, line1: 'Rua Augusta', postcode: '1100-048'});
  });
});

describe('what the member changes while the finder works is theirs', () => {
  const next = () => sent.at(-1)?.['ex.places:address'];
  const value = async () => { await click('Save'); return next(); };
  /** Look-ups that wait until they are answered, and the numbers suggested. */
  let pending: {text: string; signal?: AbortSignal; answer: (place: FoundPlace) => void}[];
  const at73: FoundPlace = {...garrett, line1: 'Rua Garrett 73', number: '73', postcode: '1200-205'};
  const slow = {client: {...lookup.client, place: (text: string, signal?: AbortSignal) => new Promise<FoundPlace>(resolve => { pending.push({text, signal, answer: resolve}); })}};
  const answer = async (place: FoundPlace) => { await act(async () => pending.at(-1)?.answer(place)); await wait(); };
  const open = async (node: React.ReactNode = <RecordForm client={objects()} object={site} onCancel={noop} onSaved={noop} />) => {
    pending = [];
    suggest = asked => /7/.test(asked) ? [{title: `Rua Garrett ${/7\d*/.exec(asked)?.[0]}`, subtitle: 'Lisboa, Portugal'}] : [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'}];
    await act(async () => root.render(<AddressLookupContext.Provider value={slow}>{node}</AddressLookupContext.Provider>));
    await wait(); await wait();
    await pickStreet();
  };
  const tap = async (number: string) => { await type('House number or name', number); await wait(250); await click(`Rua Garrett ${number}Lisboa, Portugal`); };

  it.each([['73', '73 2.º Dto', {line1: 'Rua Garrett 73', floor: '2.º', unit: 'Dto'}], ['7', '73', {line1: 'Rua Garrett 73'}]])('keeps the number as it goes on being typed after %s is tapped', async (tapped, then, parts) => {
    await open(); await answer(garrett);
    await tap(tapped);
    await type('House number or name', then);
    expect(pending.at(-1)?.signal?.aborted).toBe(true);
    await answer({...at73, line1: `Rua Garrett ${tapped}`, number: tapped});
    expect(input('House number or name').value).toBe(then);
    // Nothing is loading any more: the suggestions can be tapped again.
    await wait(250);
    expect(document.querySelectorAll('.address-finder button:disabled')).toHaveLength(0);
    expect(await value()).toEqual({...typed, ...parts});
  });

  it('keeps a postcode and a flat typed in the form after the tap, and takes the rest', async () => {
    await open(); await answer(garrett);
    await tap('73');
    await type('Postcode', '1200-999');
    await type('Flat or unit', 'Loja');
    await answer(at73);
    expect(await value()).toEqual({...typed, postcode: '1200-999', unit: 'Loja'});
  });

  it('keeps the parts typed after a street is tapped, and replaces the others', async () => {
    await open(<RecordForm client={objects()} object={site} record={record({'ex.places:address': old})} onCancel={noop} onSaved={noop} />);
    await type('Floor', '5.º');
    await answer(garrett);
    expect(await value()).toEqual({...street, line2: 'Back gate', floor: '5.º'});
  });

  it('takes the address’s country over the one the form guessed, and not over one chosen after the tap', async () => {
    const input = (key: string) => <AddressInput key={key} label="Address" value={drafts} defaultCountry="US" onChange={next => { drafts = next; void act(async () => root.render(<AddressLookupContext.Provider value={slow}>{input(key)}</AddressLookupContext.Provider>)); }} />;
    let drafts: string[] = [];
    await open(input('guessed'));
    // The guess is kept with the first part typed.
    await type('Floor', '2');
    expect(draftPart(drafts, 'country')).toBe('US');
    await answer(garrett);
    expect([draftPart(drafts, 'country'), draftPart(drafts, 'floor')]).toEqual(['PT', '2']);
    drafts = [];
    await open(input('chosen'));
    const country = document.querySelector('select') as HTMLSelectElement;
    await act(async () => { country.value = 'ES'; country.dispatchEvent(new Event('change', {bubbles: true})); });
    await answer(garrett);
    expect(draftPart(drafts, 'country')).toBe('ES');
  });

  it('leaves the whole address alone once its first line is the member’s, and says so', async () => {
    await open();
    await type('Address line 1', 'Rua Augusta 5');
    await answer(garrett);
    // Not Rua Augusta with Rua Garrett's postcode.
    expect(await value()).toEqual({line1: 'Rua Augusta 5'});
    expect(text()).toContain('so the address stays as you typed it');
    expect(text()).not.toContain('Filled in');
  });

  it('keeps a first line changed on the number’s step, whatever is typed or chosen there', async () => {
    await open(); await answer(garrett);
    await type('Address line 1', 'Rua Garrett, Loja Azul');
    await type('House number or name', '73');
    await wait(250);
    expect(input('Address line 1').value).toBe('Rua Garrett, Loja Azul');
    expect(text()).toContain('so the address stays as you typed it');
    await click('There is no number');
    expect(text()).toContain('so the address stays as you typed it');
    expect(await value()).toEqual({...street, line1: 'Rua Garrett, Loja Azul'});
  });

  it('puts an address tapped in place of a first line changed before the tap', async () => {
    await open(); await answer(garrett);
    await type('Address line 1', 'Rua Garret 7');
    await tap('73');
    await answer(at73);
    expect(await value()).toEqual({...typed, postcode: '1200-205'});
  });

  it('says that a street’s postcode may be another number’s, until there is a number', async () => {
    const said = 'The postcode is the street’s, and may differ by house number.';
    await open(); await answer(garrett);
    expect(document.querySelector('.address-finder [role="status"]')?.textContent).toContain(said);
    await type('House number or name', '73');
    expect(text()).not.toContain(said);
    await type('House number or name', '');
    // Typed in the form instead.
    await type('Address line 1', 'Rua Garrett 73');
    expect(text()).toContain(said);
    await click('There is no number');
    expect(text()).toContain(said);
  });

  it('keeps the street and number when the answer has only a town', async () => {
    await open(); await answer(garrett);
    await tap('73');
    await answer({...garrett, line1: '', street: '', number: '', postcode: '1200'});
    expect(await value()).toEqual(typed);
  });

  it('takes an address of another town whole, without the old one’s postcode', async () => {
    await open(); await answer(garrett);
    await type('Postcode', '1200-999');
    await tap('73');
    await answer({...at73, locality: 'Peniche', region: '', postcode: ''});
    expect(await value()).toEqual({line1: 'Rua Garrett 73', locality: 'Peniche', country: 'PT'});
  });
});

it('writes nothing over a first line of the member’s, whoever asks', () => {
  const draft = withFoundAddress(undefined, street);
  const theirs = withDraftPart(draft, 'line1', 'Rua Augusta 5');
  for (const since of [{filled: street}, {held: draft}, {held: draft, filled: street}]) expect(withFoundAddress(theirs, {...typed, postcode: ''}, since)).toEqual(theirs);
  expect(draftPart(withFoundAddress(draft, {...typed, postcode: ''}, {filled: street}), 'line1')).toBe('Rua Garrett 73');
});

describe('starting the place again', () => {
  it.each(['Type in the address', 'Find an existing one instead'])('%s forgets the street picked', async name => {
    // Somewhere to search, so that both are offered.
    await show(guided(journey({kind: 'place', object: 'ex.places:site', objects: ['ex.places:site'], address_field: 'ex.places:address', can_create: true})));
    await pickStreet();
    await click(name);
    expect(text()).not.toContain('House number or name');
    expect(input('Find the address').value).toBe('');
  });
});
