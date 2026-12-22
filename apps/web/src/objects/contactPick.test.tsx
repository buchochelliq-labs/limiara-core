// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type RecordListQuery} from './api';
import {guidedCreatesFromApi, type CompositeCreate, type GuidedCreate} from './guided';
import {ContactPickContext, GuidedCreateModal} from './GuidedCreate';
import {contactKind, contactValues, firstChoice, matchQuery} from './contactFill';
import {ContactPickError, createContactPickClient, pickedContactFromApi, type ContactPickClient, type PickedContact} from '../device/contactPick';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

function object(apiName: string, label: string, fields: ObjectField[], extra: Partial<ObjectDescription> = {}): ObjectDescription {
  return {apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields, ...extra};
}

function record(id: string, name: string, values: Record<string, unknown> = {}): ObjectRecord {
  return {id, name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values, related: {}};
}

const person = object('ex.people:person', 'Person', [
  field('ex.people:first_name', 'First name', 'text'),
  field('ex.people:last_name', 'Last name', 'text'),
  field('ex.people:email', 'Email', 'email', {indexed: true}),
  field('ex.people:telephone', 'Telephone', 'phone'),
  field('ex.people:notes', 'Notes', 'text'),
], {nameFrom: {fields: ['ex.people:first_name', 'ex.people:last_name'], separator: ' '}});

const objects = [
  object('ex.service:request', 'Request', [field('ex.service:client_name', 'Client name', 'text'), field('ex.service:client_phone', 'Client phone', 'phone'), field('ex.service:address', 'Address', 'address'), field('ex.service:customer', 'Customer', 'lookup')]),
  person,
  object('ex.places:site', 'Site', [field('ex.places:address', 'Site address', 'address')]),
];

const guided = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {
      name: 'customer', kind: 'pick_or_create', title: 'Who is the customer?', objects: ['ex.people:person'],
      create_options: [{name: 'new_person', label: 'New person', records: [{name: 'person', object: 'ex.people:person', fields: ['ex.people:first_name', 'ex.people:last_name', 'ex.people:email', 'ex.people:telephone']}]}],
      sets: [{field: 'ex.service:customer', step: 'customer', part: 'id'}],
    },
    {name: 'where', kind: 'place', title: 'Where is the work?', object: 'ex.places:site', address_field: 'ex.places:address', can_create: true},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

/** Field Service's steps before its customer objects are in service: the request's own fields. */
const fallback = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {name: 'customer', kind: 'fields', title: 'Who is the customer?', fields: ['ex.service:client_name', 'ex.service:client_phone'], fallback: true},
    {name: 'property', kind: 'fields', title: 'Where is the work?', fields: ['ex.service:address'], fallback: true},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

const ana: PickedContact = {
  givenName: 'Ana', familyName: 'Silva', organisation: 'Flores Lda',
  phones: [{label: 'mobile', value: '912 345 678'}, {label: 'work', value: '213 456 789'}],
  emails: [{label: 'home', value: 'ana@example.com'}],
  addresses: [{label: 'home', line1: 'Rua das Flores 12', postcode: '1200-195', locality: 'Lisboa', region: '', country: 'PT'}],
};

const bob: PickedContact = {givenName: 'Bob', familyName: '', organisation: '', phones: [], emails: [], addresses: []};

/** A customer step whose new person also asks for notes, which no contact fills in. */
const withNotes = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {
      name: 'customer', kind: 'pick_or_create', title: 'Who is the customer?', objects: ['ex.people:person'],
      create_options: [{name: 'new_person', label: 'New person', records: [{name: 'person', object: 'ex.people:person', fields: ['ex.people:first_name', 'ex.people:last_name', 'ex.people:email', 'ex.people:telephone', 'ex.people:notes']}]}],
      sets: [{field: 'ex.service:customer', step: 'customer', part: 'id'}],
    },
    {name: 'where', kind: 'place', title: 'Where is the work?', object: 'ex.places:site', address_field: 'ex.places:address', can_create: true},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

let container: HTMLDivElement;
let root: Root;
let sent: CompositeCreate[][];
let asked: {object: string; query: RecordListQuery}[];

function client(): ObjectsClient {
  return {
    ...createFixtureObjectsClient(),
    async describe(apiName) {
      const found = objects.find(item => item.apiName === apiName);
      if (!found) throw new ObjectsApiError('missing');
      return found;
    },
    async listRecords(apiName, query) {
      asked.push({object: apiName, query});
      // Ana is already a person, found by her email.
      if (apiName === 'ex.people:person' && query.filters?.['ex.people:email'] === 'ana@example.com') return {records: [record('per1', 'Ana Silva', {'ex.people:email': 'ana@example.com'})], nextCursor: null};
      return {records: [], nextCursor: null};
    },
    async composite(operations) {
      sent.push([...operations]);
      return operations.map((operation, index) => ({reference: operation.reference, record: record(`id${index}`, 'Made')}));
    },
  };
}

function picker(contact: PickedContact | null | Error, available = true): ContactPickClient & {picks: number} {
  const fake = {
    picks: 0,
    async available() { return available; },
    async pick() {
      fake.picks += 1;
      if (contact instanceof Error) throw contact;
      return contact;
    },
  };
  return fake;
}

/** A picker answering with each contact in turn. */
function pickers(...contacts: PickedContact[]): ContactPickClient {
  return {async available() { return true; }, async pick() { return contacts.shift() ?? null; }};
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
const input = (label: string): HTMLInputElement => {
  const found = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith(label));
  const control = found?.htmlFor ? document.getElementById(found.htmlFor) : found?.querySelector('input');
  if (!(control instanceof HTMLInputElement)) throw new Error(`no input ${label}`);
  return control;
};
const type = async (label: string, value: string) => {
  const control = input(label);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set;
  await act(async () => { setter?.call(control, value); control.dispatchEvent(new Event('input', {bubbles: true})); });
};

async function open(contacts: ContactPickClient | null, which: GuidedCreate = guided) {
  await act(async () => {
    root.render(<ContactPickContext.Provider value={contacts}><GuidedCreateModal client={client()} guided={which} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></ContactPickContext.Provider>);
  });
  await flush();
  await flush();
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  sent = [];
  asked = [];
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe('the contact pick client', () => {
  it('reads the shell\'s answer as inert parts, and a cancel as nothing', () => {
    expect(pickedContactFromApi({contact: null})).toBeNull();
    expect(pickedContactFromApi({contact: {givenName: 'Ana', phones: [{label: 'mobile', value: '912'}, {value: 5}], emails: 'x', addresses: [{line1: ''}, {locality: 'Lisboa'}]}})).toEqual({
      givenName: 'Ana', familyName: '', organisation: '', phones: [{label: 'mobile', value: '912'}], emails: [],
      addresses: [{label: '', line1: '', postcode: '', locality: 'Lisboa', region: '', country: ''}],
    });
  });

  it('is available only where the shell says so, and says why a pick failed', async () => {
    const answers: Response[] = [];
    const fetcher = (async () => answers.shift() ?? new Response('{}', {status: 404})) as typeof fetch;
    const contacts = createContactPickClient(fetcher);
    answers.push(new Response(JSON.stringify({available: true})));
    expect(await contacts.available()).toBe(true);
    // A browser has no such route.
    expect(await contacts.available()).toBe(false);
    expect(await createContactPickClient((async () => { throw new TypeError('offline'); }) as typeof fetch).available()).toBe(false);
    answers.push(new Response(JSON.stringify({code: 'contact_pick.busy', detail: 'open'}), {status: 409}));
    await expect(contacts.pick()).rejects.toMatchObject({code: 'contact_pick.busy'});
    answers.push(new Response(JSON.stringify({contact: null})));
    expect(await contacts.pick()).toBeNull();
  });
});

describe('what a contact fills in', () => {
  it('fills a step\'s fields by their type and name', () => {
    const kinds = person.fields.map(item => contactKind(item));
    expect(kinds).toEqual(['given', 'family', 'email', 'phone', null]);
    expect(contactKind(field('x:client_name', 'Client name', 'text'))).toBe('full');
    expect(contactKind(field('x:company', 'Company', 'text'))).toBe('organisation');
    expect(contactKind(field('x:surname', 'Surname', 'text'))).toBe('family');
    expect(contactKind(field('x:first_name', 'First', 'long_text'))).toBeNull();
    const fields = ['name', 'ex.people:first_name', 'ex.people:last_name', 'ex.people:email', 'ex.people:telephone', 'ex.people:notes'];
    expect(contactValues(person, fields, ana, firstChoice(ana), true)).toEqual({
      name: 'Ana Silva', 'ex.people:first_name': 'Ana', 'ex.people:last_name': 'Silva', 'ex.people:email': 'ana@example.com', 'ex.people:telephone': '912 345 678',
    });
    // Changing one choice fills in only that kind.
    expect(contactValues(person, fields, ana, {...firstChoice(ana), phone: '213 456 789'}, true, ['phone'])).toEqual({'ex.people:telephone': '213 456 789'});
  });

  it('matches on the name, phone and email typed', () => {
    expect(matchQuery(person, {'ex.people:first_name': ' Ana ', 'ex.people:last_name': 'Silva', 'ex.people:telephone': '912', 'ex.people:email': 'ana@example.com'})).toEqual({name: 'Ana Silva', phones: [], emails: ['ana@example.com']});
    expect(matchQuery(person, {'ex.people:last_name': 'S', 'ex.people:telephone': '912 345 678'})).toEqual({name: '', phones: ['912 345 678'], emails: []});
  });
});

describe('Pick from Contacts on the customer step', () => {
  it('is not offered where the phone has no picker', async () => {
    await open(picker(ana, false));
    expect(findButton('Pick from Contacts')).toBeUndefined();
    await act(async () => root.unmount());
    root = createRoot(container);
    await open(null);
    expect(findButton('Pick from Contacts')).toBeUndefined();
  });

  it('fills in a new customer, lets the member choose another phone, offers matches and fills the place step\'s address', async () => {
    const contacts = picker(ana);
    await open(contacts);
    await click(button('Pick from Contacts'));
    await flush();
    expect(contacts.picks).toBe(1);
    // The create option is chosen and filled in, all editable.
    expect(button('New person').getAttribute('aria-pressed')).toBe('true');
    expect(input('First name').value).toBe('Ana');
    expect(input('Last name').value).toBe('Silva');
    expect(input('Email').value).toBe('ana@example.com');
    expect(input('Telephone').value).toBe('912 345 678');
    expect(text()).toContain('Filled in from Contacts.');
    // Two phones: the first is used until the member chooses the other.
    expect(text()).toContain('Which phone number?');
    const work = Array.from(document.querySelectorAll<HTMLLabelElement>('.guided__contact-choice label')).find(item => item.textContent?.includes('213 456 789'));
    await act(async () => { work?.querySelector('input')?.click(); });
    expect(input('Telephone').value).toBe('213 456 789');
    expect(input('First name').value).toBe('Ana');

    // Ana is already a person: found by her email, as the member, once typing pauses.
    await wait(450);
    expect(asked).toContainEqual({object: 'ex.people:person', query: {filters: {'ex.people:email': 'ana@example.com'}, limit: 3}});
    expect(asked).toContainEqual({object: 'ex.people:person', query: {search: 'Ana Silva', limit: 3}});
    expect(text()).toContain('Already in your contacts?');

    // Going on with a new person: the place step starts with her address.
    await click(button('Next'));
    expect(text()).toContain('The address from Contacts is filled in.');
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    await type('Address line 1', 'Rua das Flores 14');
    await type('Site name', 'Home');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    await click(button('Create'));
    await flush();
    expect(sent[0]?.map(operation => [operation.object, operation.values])).toEqual([
      ['ex.people:person', {'ex.people:first_name': 'Ana', 'ex.people:last_name': 'Silva', 'ex.people:email': 'ana@example.com', 'ex.people:telephone': '213 456 789'}],
      ['ex.places:site', {name: 'Home', 'ex.places:address': {line1: 'Rua das Flores 14', postcode: '1200-195', locality: 'Lisboa', country: 'PT'}}],
      ['ex.service:request', {name: 'Leak', 'ex.service:customer': '@{r1.id}'}],
    ]);
  });

  it('picks an existing record the member chooses from the matches', async () => {
    await open(picker(ana));
    await click(button('New person'));
    await type('Email', 'ana@example.com');
    await wait(450);
    const match = document.querySelector<HTMLButtonElement>('.guided__matches .guided__result');
    expect(match?.textContent).toContain('Ana Silva');
    await click(match as HTMLButtonElement);
    expect(text()).toContain('Chosen: Ana Silva (Person)');
  });

  it('says so when the contacts could not be opened, and saves nothing', async () => {
    await open(picker(new ContactPickError('contact_pick.busy', 'open')));
    await click(button('Pick from Contacts'));
    await flush();
    expect(text()).toContain('Contacts is already open.');
    await act(async () => root.unmount());
    root = createRoot(container);
    await open(picker(new ContactPickError('contact_pick.failed', '')));
    await click(button('Pick from Contacts'));
    await flush();
    expect(text()).toContain('Contacts could not be opened.');
    // Cancelling changes nothing.
    await act(async () => root.unmount());
    root = createRoot(container);
    await open(picker(null));
    await click(button('Pick from Contacts'));
    await flush();
    expect(findButton('New person')?.getAttribute('aria-pressed')).toBe('false');
    expect(sent).toEqual([]);
  });

  it('fills in the request\'s own client fields while the customer objects are not in service', async () => {
    await open(picker(ana), fallback);
    await click(button('Pick from Contacts'));
    await flush();
    expect(input('Client name').value).toBe('Ana Silva');
    expect(input('Client phone').value).toBe('912 345 678');
    await click(button('Next'));
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    expect(document.querySelector<HTMLSelectElement>('select[autocomplete="country"]')?.value).toBe('PT');
    // The work step's record name is never filled in from a contact.
    await click(button('Next'));
    expect(input('Request name').value).toBe('');
  });

  it('clears the last contact\'s details on a new pick, keeping what the member typed that no pick filled', async () => {
    await open(pickers(ana, bob), withNotes);
    await click(button('Pick from Contacts'));
    await flush();
    await type('Notes', 'Gate code 4');
    // An edit to what the pick filled is still Ana's: it goes with her.
    await type('Email', 'ana.work@example.com');
    // Ana's address is carried to the place step, where the member names the site.
    await click(button('Next'));
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    await type('Site name', 'Home');
    await click(button('Back'));
    await click(button('Pick from Contacts'));
    await flush();
    expect(input('First name').value).toBe('Bob');
    expect(input('Last name').value).toBe('');
    expect(input('Email').value).toBe('');
    expect(input('Telephone').value).toBe('');
    expect(input('Notes').value).toBe('Gate code 4');
    await click(button('Next'));
    expect(input('Address line 1').value).toBe('');
    expect(input('Site name').value).toBe('Home');
  });

  it('clears the last contact\'s details on a new pick while the customer objects are not in service', async () => {
    await open(pickers(ana, bob), fallback);
    await click(button('Pick from Contacts'));
    await flush();
    await click(button('Next'));
    expect(input('Address line 1').value).toBe('Rua das Flores 12');
    await click(button('Back'));
    await click(button('Pick from Contacts'));
    await flush();
    expect(input('Client name').value).toBe('Bob');
    expect(input('Client phone').value).toBe('');
    await click(button('Next'));
    expect(input('Address line 1').value).toBe('');
  });
});
