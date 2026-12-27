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

const lookup = {client: {state: async () => state, suggest: async (text: string) => suggest(text), place: async (text: string) => found(text)}};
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
    expect(document.activeElement).toBe(input('House number'));
    await finish();
    expect(sent[0]?.[name]).toEqual(street);
  });

  it('keeps the number typed when nothing is tapped, and says to check the postcode', async () => {
    await show(guided(which));
    await pickStreet();
    await type('House number', '73');
    await wait(250);
    expect(document.querySelector('.address-finder [role="status"]')?.textContent).toContain('add the postcode');
    await finish();
    expect(sent[0]?.[name]).toEqual(typed);
  });

  it('keeps it when Next is tapped before the suggestions come', async () => {
    await show(guided(which));
    await pickStreet();
    await type('House number', '73');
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
    await type('House number', '73');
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
    await type('House number', '73');
    await click('Save');
    expect(sent[1]?.['ex.places:address']).toEqual(typed);
  });

  it('replaces the old address on an edit, its door too', async () => {
    await show(<RecordForm client={objects()} object={site} record={record({'ex.places:address': old})} onCancel={noop} onSaved={noop} />);
    await pickStreet();
    await click('Save');
    expect(sent[0]?.['ex.places:address']).toEqual({...street, line2: 'Back gate'});
    await type('House number', '73');
    await click('Save');
    expect(sent[1]?.['ex.places:address']).toEqual({...typed, line2: 'Back gate'});
  });

  it('is the same for a quick action', async () => {
    await show(<RecordModal client={objects()} object={site} record={record({'ex.places:address': old})} only={['ex.places:address']} run="move" onClose={noop} onSaved={noop} onNavigate={noop} />);
    await pickStreet();
    await type('House number', '73');
    await click('Save');
    expect(sent[0]?.['ex.places:address']).toEqual({...typed, line2: 'Back gate'});
  });
});

describe('the number refines the street without undoing what the member typed below', () => {
  const open = async () => { await show(<RecordForm client={objects()} object={site} onCancel={noop} onSaved={noop} />); await pickStreet(); };
  const value = async () => { await click('Save'); return sent.at(-1)?.['ex.places:address']; };

  it('keeps a postcode and a flat typed there, and goes back to the street when the number is cleared', async () => {
    await open();
    await type('House number', '7');
    await type('Postcode', '1200-999');
    await type('Flat or unit', 'Loja');
    await type('House number', '73');
    expect(await value()).toEqual({...typed, postcode: '1200-999', unit: 'Loja'});
    await type('House number', '');
    await type('House number', '74');
    expect(await value()).toEqual({...typed, line1: 'Rua Garrett 74', postcode: '1200-999', unit: 'Loja'});
  });

  it('gives the street its postcode back when the number is cleared', async () => {
    await open();
    await type('House number', '73');
    await type('House number', '');
    expect(await value()).toEqual(street);
  });

  it('puts a floor and a flat typed after the number in their own boxes, and takes them out again', async () => {
    await open();
    await type('House number', '73 2.º Dto');
    expect(await value()).toEqual({...typed, floor: '2.º', unit: 'Dto'});
    await type('House number', '73');
    expect(await value()).toEqual(typed);
  });

  it('takes the postcode of a suggestion tapped, and keeps the door', async () => {
    suggest = asked => /\d/.test(asked) ? [{title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'}] : [{title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'}];
    found = asked => asked.includes('73') ? {...garrett, line1: 'Rua Garrett 73', number: '73', postcode: '1200-205'} : garrett;
    await open();
    await type('House number', '73 2.º Dto');
    await wait(250);
    await type('Building or house name', 'Aurora');
    // The address tapped has a postcode, which is the one meant.
    await type('Postcode', '1200-999');
    await click('Rua Garrett 73Lisboa, Portugal');
    expect(await value()).toEqual({...typed, postcode: '1200-205', floor: '2.º', unit: 'Dto', building: 'Aurora'});
  });

  it('leaves the address filled in after Change, and another street replaces it whole', async () => {
    await open();
    await type('House number', '73 2.º Dto');
    await click('Change');
    expect(await value()).toMatchObject({line1: 'Rua Garrett 73', floor: '2.º'});
    found = () => ({...garrett, line1: 'Rua Augusta', street: 'Rua Augusta', postcode: '1100-048'});
    await click('Rua GarrettLisboa, Portugal');
    expect(await value()).toEqual({...street, line1: 'Rua Augusta', postcode: '1100-048'});
  });
});
