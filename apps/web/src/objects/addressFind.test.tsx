// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {guidedCreatesFromApi, type CompositeCreate, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {AddressInput} from './AddressField';
import {AddressLookupContext, type AddressLookupContextValue} from '../workspace/AddressFinder';
import {AddressLookupError, createAddressLookupClient, placeFrom, suggestionsFrom, type AddressLookupClient, type AddressLookupState, type AddressSuggestion, type FoundPlace} from '../workspace/addressLookup';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};

function field(apiName: string, label: string, type: ObjectField['type']): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1};
}

function object(apiName: string, label: string, fields: ObjectField[]): ObjectDescription {
  return {apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields};
}

function record(id: string, name: string): ObjectRecord {
  return {id, name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values: {}, related: {}};
}

const objects = [
  object('ex.service:request', 'Request', [field('ex.service:address', 'Address', 'address')]),
  object('ex.places:site', 'Site', [field('ex.places:address', 'Site address', 'address'), field('ex.places:notes', 'Notes', 'text')]),
];

const guided = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {name: 'where', kind: 'place', title: 'Where is the work?', object: 'ex.places:site', address_field: 'ex.places:address', can_create: true},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

const on: AddressLookupState = {available: true, on: true, provider: 'Apple Maps', listsNumbers: false, needsConnection: true, countryUsed: true, pauseMs: 300, minChars: 3};
const flores: FoundPlace = {line1: 'Rua das Flores 12', street: 'Rua das Flores', number: '12', postcode: '1200-195', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};

let container: HTMLDivElement;
let root: Root;
let sent: CompositeCreate[][];
let engine: Partial<ObjectsClient>;

function objectsClient(): ObjectsClient {
  return {
    ...createFixtureObjectsClient(),
    async describe(apiName) {
      const found = objects.find(item => item.apiName === apiName);
      if (!found) throw new ObjectsApiError('missing');
      return found;
    },
    async listRecords() { return {records: [], nextCursor: null}; },
    async composite(operations) {
      sent.push([...operations]);
      return operations.map((operation, index) => ({reference: operation.reference, record: record(`id${index}`, 'Made')}));
    },
    ...engine,
  };
}

/** The shell's lookup, answering from what each test sets; it records what was sent. */
function lookup(state: AddressLookupState, answers: {suggest?: (text: string) => AddressSuggestion[] | Error; place?: (text: string) => FoundPlace | null | Error} = {}) {
  const fake: {state: AddressLookupState; suggested: string[]; placed: string[]; client: AddressLookupClient} = {
    state: {...state},
    suggested: [] as string[],
    placed: [] as string[],
    client: {
      async state() { return fake.state; },
      async suggest(text) {
        fake.suggested.push(text);
        const answer = answers.suggest?.(text) ?? [{title: 'Rua das Flores 12', subtitle: '1200-195 Lisboa, Portugal'}];
        if (answer instanceof Error) throw answer;
        return answer;
      },
      async list() { return {rows: [], total: 0}; },
      async place(text) {
        fake.placed.push(text);
        const answer = answers.place ? answers.place(text) : flores;
        if (answer instanceof Error) throw answer;
        return answer;
      },
    },
  };
  return fake;
}

const flush = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
const text = () => (document.body.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const findButton = (label: string) => Array.from(document.querySelectorAll('button')).find(item => item.textContent === label);
const button = (label: string) => {
  const found = findButton(label);
  if (!found) throw new Error(`no button ${label}`);
  return found;
};
const click = (element: HTMLElement) => act(async () => { element.click(); });
const findInput = (label: string): HTMLInputElement | null => {
  const found = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith(label));
  const control = found?.htmlFor ? document.getElementById(found.htmlFor) : found?.querySelector('input');
  return control instanceof HTMLInputElement ? control : null;
};
const input = (label: string): HTMLInputElement => {
  const control = findInput(label);
  if (!control) throw new Error(`no input ${label}`);
  return control;
};
const type = async (label: string, value: string) => {
  const control = input(label);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set;
  await act(async () => { setter?.call(control, value); control.dispatchEvent(new Event('input', {bubbles: true})); });
};

async function open(value: AddressLookupContextValue | null, journey: GuidedCreate = guided) {
  await act(async () => {
    root.render(<AddressLookupContext.Provider value={value}><GuidedCreateModal client={objectsClient()} guided={journey} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></AddressLookupContext.Provider>);
  });
  await flush();
  await flush();
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  sent = [];
  engine = {};
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe('the address lookup client', () => {
  it('reads suggestions and places as inert, bounded text', () => {
    expect(suggestionsFrom({suggestions: [{title: ' Rua\u0000 das Flores ', subtitle: 7}, {title: ''}, 'x', {title: 'a'.repeat(300), subtitle: 'Lisboa'}]})).toEqual([
      {title: 'Rua das Flores', subtitle: ''},
      {title: 'a'.repeat(200), subtitle: 'Lisboa'},
    ]);
    expect(suggestionsFrom({suggestions: Array.from({length: 120}, (_, n) => ({title: `R ${n}`}))})).toHaveLength(100);
    expect(suggestionsFrom(null)).toEqual([]);
    expect(placeFrom({place: {line1: 'Rua das Flores 12', street: 'Rua das\u0000 Flores', number: '12', postcode: '1200-195', locality: 'Lisboa', country: 'pt', latitude: 38.7, longitude: -9.1}})).toEqual({line1: 'Rua das Flores 12', street: 'Rua das Flores', number: '12', postcode: '1200-195', locality: 'Lisboa', region: '', country: 'PT'});
    // A provider's own id is whole or left out, never cut or cleaned.
    expect(suggestionsFrom({suggestions: ['a b/&=é', 7, '', 'a\nb', 'x'.repeat(513)].map(id => ({title: 'Rua', id}))})).toEqual([{title: 'Rua', subtitle: '', id: 'a b/&=é'}, ...Array.from({length: 4}, () => ({title: 'Rua', subtitle: ''}))]);
    // A country that is not two letters is left for the member to choose; nothing usable is no place.
    expect(placeFrom({place: {locality: 'Lisboa', country: 'Portugal'}})?.country).toBe('');
    expect(placeFrom({place: {region: 'Lisboa'}})).toBeNull();
    expect(placeFrom({place: null})).toBeNull();
  });

  it('sends only the typed text and says why a lookup was refused', async () => {
    const asked: string[] = [];
    const answers: Response[] = [];
    const fetcher = (async (url: string) => { asked.push(url); return answers.shift() ?? new Response('{}', {status: 500}); }) as unknown as typeof fetch;
    const client = createAddressLookupClient(fetcher);
    answers.push(new Response(JSON.stringify({suggestions: [{title: 'Rua das Flores', subtitle: 'Lisboa'}], provider: 'Apple Maps'})));
    expect(await client.suggest('Rua das & Flores')).toEqual([{title: 'Rua das Flores', subtitle: 'Lisboa'}]);
    expect(asked[0]).toBe('/api/device/address-lookup/suggestions?text=Rua+das+%26+Flores');
    answers.push(new Response(JSON.stringify({code: 'address_lookup.daily_limit'}), {status: 429}));
    await expect(client.place('Rua das Flores')).rejects.toMatchObject({problem: 'daily_limit'});
    expect(asked[1]).toBe('/api/device/address-lookup/place?text=Rua+das+Flores');
    answers.push(new Response(JSON.stringify({place: null})));
    await client.place('Rua', undefined, 'a b/&=é');
    expect(new URLSearchParams(asked[2]?.split('?')[1]).get('id')).toBe('a b/&=é');
    // An answer the client does not know reads as unavailable.
    answers.push(new Response('not json', {status: 502}));
    await expect(client.suggest('Rua')).rejects.toMatchObject({problem: 'unavailable'});
  });
});

describe('finding the address on the place step', () => {
  it('suggests addresses after a pause and fills in the one picked, for the member to edit', async () => {
    const maps = lookup(on);
    await open({client: maps.client});
    // Nothing is sent before three characters, nor before the pause.
    await type('Find the address', 'Ru');
    await wait(350);
    expect(maps.suggested).toEqual([]);
    await type('Find the address', 'Rua das Fl');
    await wait(100);
    expect(maps.suggested).toEqual([]);
    await wait(300);
    expect(maps.suggested).toEqual(['Rua das Fl']);
    const suggestion = document.querySelector<HTMLButtonElement>('.address-finder__suggestion');
    expect(suggestion?.textContent).toBe('Rua das Flores 121200-195 Lisboa, Portugal');
    await click(suggestion as HTMLButtonElement);
    await flush();
    expect(maps.placed).toEqual(['Rua das Flores 12, 1200-195 Lisboa, Portugal']);
    expect(text()).toContain('Filled in from Apple Maps. Check it before you go on.');
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    await type('Address line 1', 'Rua das Flores 14');
    await type('Site name', 'Home');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    await click(button('Create'));
    await flush();
    // The address is the member's to keep; the coordinates are never stored.
    expect(sent[0]?.[0]?.values).toEqual({name: 'Home', 'ex.places:address': {line1: 'Rua das Flores 14', postcode: '1200-195', locality: 'Lisboa', region: 'Lisboa', country: 'PT'}});
  });

  it('keeps what the member already typed when an address is found', async () => {
    const maps = lookup(on);
    await open({client: maps.client});
    await click(button('Type in the address'));
    await type('Site name', 'Home');
    await type('Find the address', 'Rua das');
    await wait(350);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    expect(input('Site name').value).toBe('Home');
  });

  it('keeps what the member types while the picked address is still loading', async () => {
    let answer: (found: FoundPlace) => void = () => undefined;
    const maps = lookup(on);
    maps.client.place = text => { maps.placed.push(text); return new Promise(resolve => { answer = resolve; }); };
    await open({client: maps.client});
    await click(button('Type in the address'));
    await type('Find the address', 'Rua das');
    await wait(350);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await type('Site name', 'Home');
    await act(async () => { answer(flores); });
    await flush();
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    expect(input('Site name').value).toBe('Home');
  });

  it('keeps the step open for the number of a street, and fills in an address saved there with its door', async () => {
    const street: FoundPlace = {...flores, line1: 'Rua das Flores', number: ''};
    const maps = lookup(on, {suggest: () => [{title: 'Rua das Flores', subtitle: 'Lisboa, Portugal'}], place: () => street});
    const saved = {...record('s1', 'Loja'), values: {'ex.places:address': {line1: 'Rua das Flores 40', unit: 'Esq', floor: '2.º', postcode: '1200-195', locality: 'Lisboa', country: 'PT'}}};
    engine = {
      search: async () => [{object: 'ex.places:site', label: 'Site', pluralLabel: 'Sites', records: [{id: 's1', name: 'Loja', fields: {}}], hasMore: false}],
      getRecord: async () => saved,
    };
    await open({client: maps.client});
    await type('Find the address', 'Rua das');
    await wait(350);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(input('House number or name').value).toBe('');
    // The street is filled in already, for Next to keep.
    expect(input('Address line 1').value).toBe('Rua das Flores');
    await click(button('Rua das Flores 40, 2.º Esq, 1200-195 LisboaLoja'));
    await flush();
    expect([input('Address line 1').value, input('Floor').value, input('Flat or unit').value]).toEqual(['Rua das Flores 40', '2.º', 'Esq']);
  });

  it('asks for a place with at most the 200 characters the shell accepts', async () => {
    const maps = lookup(on, {suggest: () => [{title: `Rua ${'a'.repeat(160)}`, subtitle: `Lisboa ${'b'.repeat(160)}`}]});
    await open({client: maps.client});
    await type('Find the address', 'Rua das');
    await wait(350);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(maps.placed).toHaveLength(1);
    expect(maps.placed[0]?.length).toBeLessThanOrEqual(200);
    expect(maps.placed[0]?.startsWith(`Rua ${'a'.repeat(160)}, Lisboa`)).toBe(true);
  });

  it('says when today\'s lookups are used up or the maps cannot be reached, and leaves typing', async () => {
    const maps = lookup(on, {suggest: () => new AddressLookupError('daily_limit')});
    await open({client: maps.client});
    await type('Find the address', 'Rua das');
    await wait(350);
    expect(text()).toContain('Today’s address suggestions are used up. Type the address in yourself.');
    // Used up: nothing more is sent today from this step.
    await type('Find the address', 'Rua das Flores');
    await wait(350);
    expect(maps.suggested).toEqual(['Rua das']);
    expect(findButton('Type in the address')).toBeDefined();

    await act(async () => root.unmount());
    root = createRoot(container);
    const down = lookup(on, {place: () => new AddressLookupError('failed')});
    await open({client: down.client});
    await type('Find the address', 'Rua das');
    await wait(350);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(text()).toContain('Apple Maps could not be reached. Try again, or type the address in yourself.');
    expect(findInput('Address line 1')).toBeNull();
  });

  it('offers nothing in a browser, offline, or when the workspace turned it off', async () => {
    await open(null);
    expect(findInput('Find the address')).toBeNull();
    expect(text()).toContain('Type in the address');

    await act(async () => root.unmount());
    root = createRoot(container);
    const off = lookup({...on, on: false});
    await open({client: off.client});
    expect(findInput('Find the address')).toBeNull();
    expect(text()).not.toContain('Suggest addresses from Apple Maps?');

    await act(async () => root.unmount());
    root = createRoot(container);
    const onLine = Object.getOwnPropertyDescriptor(Navigator.prototype, 'onLine') ?? Object.getOwnPropertyDescriptor(navigator, 'onLine');
    Object.defineProperty(navigator, 'onLine', {configurable: true, get: () => false});
    try {
      const maps = lookup(on);
      await open({client: maps.client});
      expect(findInput('Find the address')).toBeNull();
    } finally {
      if (onLine) Object.defineProperty(navigator, 'onLine', onLine);
      else delete (navigator as {onLine?: boolean}).onLine;
    }
  });
});

describe('no question on the place step', () => {
  it('offers the box at once, with no question, and says where suggestions come from only beside them', async () => {
    const maps = lookup(on);
    await open({client: maps.client});
    expect(text()).not.toContain('Suggest addresses from');
    expect(text()).not.toContain('Turn on');
    expect(input('Find the address').placeholder).toBe('Street, postcode or place');
    expect(text()).not.toContain('Suggestions from Apple Maps');
    await type('Find the address', 'Rua das');
    await wait(350);
    expect(document.querySelector('.address-finder__source')?.textContent?.replace(/[\u2068\u2069]/g, '')).toBe('Suggestions from Apple Maps');
    expect(document.querySelector('.address-finder__list')?.getAttribute('aria-label')?.replace(/[\u2068\u2069]/g, '')).toBe('Suggestions from Apple Maps');
  });
});

describe('finding the address wherever an address is typed', () => {
  // Field Service's "Where is the work?" asks the request's own address while
  // Contacts' properties are not in service: a fields step, not a place step.
  const fallback = guidedCreatesFromApi([{
    id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
    steps: [
      {name: 'where', kind: 'fields', title: 'Where is the work?', fields: ['ex.service:address'], fallback: true},
      {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
    ],
  }])[0] as GuidedCreate;

  it("finds the record's own address on a step that falls back to it", async () => {
    const maps = lookup(on);
    await open({client: maps.client}, fallback);
    await type('Find the address', 'Rua das Fl');
    await wait(400);
    expect(maps.suggested).toEqual(['Rua das Fl']);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(text()).toContain('Filled in from Apple Maps. Check it before you go on.');
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    await click(button('Create'));
    await flush();
    expect(sent[0]?.[0]?.values).toEqual({name: 'Leak', 'ex.service:address': {line1: 'Rua das Flores 12', postcode: '1200-195', locality: 'Lisboa', region: 'Lisboa', country: 'PT'}});
  });

  it('offers it on any address input, such as the full form, keeping a second line typed', async () => {
    const maps = lookup(on);
    let value: unknown = ['', 'Flat 3', '', '', '', 'GB', '', ''];
    const render = () => root.render(<AddressLookupContext.Provider value={{client: maps.client}}><AddressInput label="Site address" value={value} onChange={next => { value = next; render(); }} /></AddressLookupContext.Provider>);
    await act(async () => render());
    await flush();
    await type('Find the address', 'Rua das Fl');
    await wait(400);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    expect(value).toEqual(['Rua das Flores 12', 'Flat 3', 'Lisboa', 'Lisboa', '1200-195', 'PT', '', '', '', '', '', '', '', '']);
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
  });

  it('drops the old map position when a found address replaces the text, so directions go to the new one', async () => {
    const maps = lookup(on);
    let value: unknown = ['Old Road 1', 'Flat 3', 'Porto', '', '4000-001', 'PT', '41.15', '-8.61', 'Old House', 'Esq', '3.º', 'uprn', '100023336956', '{"annex":"B"}'];
    const render = () => root.render(<AddressLookupContext.Provider value={{client: maps.client}}><AddressInput label="Site address" value={value} onChange={next => { value = next; render(); }} /></AddressLookupContext.Provider>);
    await act(async () => render());
    await flush();
    await type('Find the address', 'Rua das Fl');
    await wait(400);
    await click(document.querySelector<HTMLButtonElement>('.address-finder__suggestion') as HTMLButtonElement);
    await flush();
    // The old address's building, unit, floor and property reference go with its position (ADR 0053 §4), and so does a part carried for it; the second line stays.
    expect(value).toEqual(['Rua das Flores 12', 'Flat 3', 'Lisboa', 'Lisboa', '1200-195', 'PT', '', '', '', '', '', '', '', '']);
  });

  it('is not offered in a browser, nor once on the place step', async () => {
    await act(async () => root.render(<AddressInput label="Site address" value={undefined} onChange={() => undefined} />));
    await flush();
    expect(findInput('Find the address')).toBeNull();
    await act(async () => root.unmount());
    root = createRoot(container);
    const maps = lookup(on);
    await open({client: maps.client});
    await click(button('Type in the address'));
    expect(document.querySelectorAll('.address-finder')).toHaveLength(1);
  });
});
