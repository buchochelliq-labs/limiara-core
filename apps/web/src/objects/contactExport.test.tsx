// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n';
import {ContactAddError, createContactAddClient, type ContactAddClient, type ContactAddState, type NewContactRequest} from '../device/contactAdd';
import type {ObjectDescription, ObjectField, ObjectRecord} from './api';
import {AddToContactsButton, CONTACT_EXPORT_MOST, CONTACT_EXPORT_NAME_MAX, ContactAddContext, contactFromRecord} from './contactExport';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Rui'};
const hidden = {access: {read: false, edit: false}} as Partial<ObjectField>;

function field(apiName: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label: apiName, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

function object(apiName: string, fields: ObjectField[]): ObjectDescription {
  return {apiName, label: apiName, pluralLabel: apiName, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: 'Name', inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields};
}

function record(name: string, values: Record<string, unknown>, extra: Partial<ObjectRecord> = {}): ObjectRecord {
  return {id: 'rec1', name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values, related: {}, ...extra};
}

const person = object('ex.people:person', [
  field('ex.people:first_name', 'text'),
  field('ex.people:last_name', 'text'),
  field('ex.people:organisation', 'text'),
  field('ex.people:telephone', 'phone'),
  field('ex.people:mobile', 'phone'),
  field('ex.people:email', 'email'),
  field('ex.people:notes', 'text'),
  field('ex.people:home', 'address'),
  field('ex.people:employer', 'lookup', {referenceObject: 'ex.people:company'}),
]);

const ana = () => record('Ana Silva', {
  'ex.people:first_name': 'Ana', 'ex.people:last_name': 'Silva', 'ex.people:organisation': 'Flores Lda',
  'ex.people:telephone': '+351912345678', 'ex.people:mobile': '+351912345678', 'ex.people:email': 'ana@example.com',
  'ex.people:notes': 'Gate code 1234', 'ex.people:employer': 'co1',
  'ex.people:home': {line1: 'Rua das Flores 12', postcode: '1200-195', locality: 'Lisboa', country: 'PT', latitude: 38.7, longitude: -9.1},
});

describe('what the New Contact screen is filled with', () => {
  it('takes the name, the phones, the emails and the first address, and nothing else', () => {
    expect(contactFromRecord(person, ana())).toEqual({
      object: 'ex.people:person', record: 'rec1', givenName: 'Ana', familyName: 'Silva',
      phones: ['+351912345678'], emails: ['ana@example.com'],
      address: {line1: 'Rua das Flores 12', line2: '', postcode: '1200-195', locality: 'Lisboa', region: '', country: 'PT'},
    } satisfies NewContactRequest);
  });

  it('uses a client name field, or else the record name, when there are no first and last names', () => {
    const job = object('ex.service:job', [field('ex.service:client_name', 'text'), field('ex.service:client_phone', 'phone')]);
    expect(contactFromRecord(job, record('JOB-1', {'ex.service:client_name': 'Rui Costa', 'ex.service:client_phone': '+351210000000'}))).toMatchObject({givenName: 'Rui Costa', familyName: ''});
    const lead = object('ex.sales:lead', [field('ex.sales:email', 'email')]);
    expect(contactFromRecord(lead, record('Marta Reis', {'ex.sales:email': 'marta@example.com'}))).toMatchObject({givenName: 'Marta Reis', phones: [], emails: ['marta@example.com']});
  });

  it('passes over fields the member may not read, and masked values', () => {
    const guarded = object('ex.people:person', [
      field('ex.people:first_name', 'text'), field('ex.people:last_name', 'text', hidden),
      field('ex.people:telephone', 'phone', hidden), field('ex.people:mobile', 'phone'),
      field('ex.people:email', 'email'), field('ex.people:home', 'address'),
    ]);
    const masked = record('Ana Silva', {
      'ex.people:first_name': 'Ana', 'ex.people:last_name': 'Silva', 'ex.people:telephone': '+351912345678',
      'ex.people:mobile': '+351934000000', 'ex.people:email': {masked: 'a•••@e•••.com', revealable: true},
      'ex.people:home': {masked: '••••', revealable: false},
    });
    expect(contactFromRecord(guarded, masked)).toEqual({object: 'ex.people:person', record: 'rec1', givenName: 'Ana', familyName: '', phones: ['+351934000000'], emails: [], address: null});
  });

  it('needs a readable name and a phone or email', () => {
    expect(contactFromRecord(person, record('••••', {'ex.people:first_name': '••••', 'ex.people:telephone': '+351912345678'}))).toBeNull();
    expect(contactFromRecord(person, record('Ana', {'ex.people:first_name': 'Ana', 'ex.people:home': {line1: 'Rua das Flores 12'}}))).toBeNull();
    expect(contactFromRecord(person, {...ana(), isDeleted: true})).toBeNull();
  });

  it('offers each name part up to the shell\'s limit of 255 characters, and no longer', () => {
    const named = (first: string, last: string) => record('x', {'ex.people:first_name': first, 'ex.people:last_name': last, 'ex.people:telephone': '+351912345678'});
    const longest = 'é'.repeat(CONTACT_EXPORT_NAME_MAX);
    expect(CONTACT_EXPORT_NAME_MAX).toBe(255);
    expect(contactFromRecord(person, named(longest, longest))).toMatchObject({givenName: longest, familyName: longest});
    expect(contactFromRecord(person, named(`${longest}x`, 'Silva'))).toBeNull();
    expect(contactFromRecord(person, named('Ana', `${longest}x`))).toBeNull();
  });

  it('keeps at most five phones and five emails', () => {
    const many = object('ex.people:person', Array.from({length: 7}, (_, index) => field(`ex.people:phone${index}`, 'phone')));
    const values = Object.fromEntries(Array.from({length: 7}, (_, index) => [`ex.people:phone${index}`, `+35191000000${index}`]));
    expect(contactFromRecord(many, record('Ana', values))?.phones).toHaveLength(CONTACT_EXPORT_MOST);
  });
});

describe('the Add to Contacts client', () => {
  it('reads the shell\'s answer, and says why an add was refused', async () => {
    const answers: Response[] = [];
    const sent: RequestInit[] = [];
    const fetcher = (async (_: unknown, init?: RequestInit) => { if (init) sent.push(init); return answers.shift() ?? new Response('{}', {status: 404}); }) as typeof fetch;
    const client = createContactAddClient(fetcher);
    answers.push(new Response(JSON.stringify({available: true, on: true})));
    expect(await client.state()).toEqual({available: true, on: true});
    answers.push(new Response(JSON.stringify({available: false, on: true})));
    expect(await client.state()).toEqual({available: false, on: false});
    // A browser has no such route.
    expect(await client.state()).toEqual({available: false, on: false});
    const asked = contactFromRecord(person, ana());
    if (!asked) throw new Error('a contact');
    answers.push(new Response(JSON.stringify({result: 'saved'})));
    expect(await client.add(asked)).toBe('saved');
    expect(JSON.parse(String(sent.at(-1)?.body))).toEqual(asked);
    answers.push(new Response(JSON.stringify({result: 'cancelled'})));
    expect(await client.add(asked)).toBe('cancelled');
    answers.push(new Response(JSON.stringify({code: 'contacts_add.off'}), {status: 403}));
    await expect(client.add(asked)).rejects.toMatchObject({code: 'contacts_add.off'});
  });
});

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

function phone(state: ContactAddState | Promise<ContactAddState>, add: ContactAddClient['add'] = async () => 'saved'): ContactAddClient & {added: NewContactRequest[]} {
  const added: NewContactRequest[] = [];
  return {added, state: async () => state, add: async request => { added.push(request); return add(request); }};
}

const settle = async () => { for (let index = 0; index < 5; index += 1) await act(async () => { await Promise.resolve(); }); };

async function show(client: ContactAddClient | null, value: ObjectRecord = ana(), preferred = ['en-GB'], description: ObjectDescription = person) {
  const onNotice = vi.fn();
  const onError = vi.fn();
  await act(async () => root.render(<LanguageProvider preferred={preferred}><ContactAddContext.Provider value={client}>
    <AddToContactsButton object={description} record={value} onNotice={onNotice} onError={onError} />
  </ContactAddContext.Provider></LanguageProvider>));
  await settle();
  if (preferred[0] === 'pt-PT') for (let index = 0; index < 400 && client && !container.textContent?.includes('Contactos'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
  return {onNotice, onError};
}

const button = () => container.querySelector('button');

describe('the Add to Contacts button', () => {
  it('shows when every condition holds', async () => {
    await show(phone({available: true, on: true}));
    expect(button()?.textContent).toBe('Add to Contacts');
  });

  it('is absent without the native shell\'s New Contact screen (a browser, or a phone without it)', async () => {
    await show(null);
    expect(button()).toBeNull();
    await show(phone({available: false, on: false}));
    expect(button()).toBeNull();
  });

  it('is absent while the workspace does not allow it', async () => {
    await show(phone({available: true, on: false}));
    expect(button()).toBeNull();
  });

  it('is absent while the device is still being asked', async () => {
    await show(phone(new Promise<ContactAddState>(() => undefined)));
    expect(button()).toBeNull();
  });

  it('is absent without a readable name, or without a phone or email', async () => {
    const client = phone({available: true, on: true});
    await show(client, record('••••', {'ex.people:first_name': '••••', 'ex.people:telephone': '+351912345678'}));
    expect(button()).toBeNull();
    await show(client, record('Ana', {'ex.people:first_name': 'Ana'}));
    expect(button()).toBeNull();
    const guarded = object('ex.people:person', [field('ex.people:first_name', 'text'), field('ex.people:telephone', 'phone', hidden)]);
    await show(client, record('Ana', {'ex.people:first_name': 'Ana', 'ex.people:telephone': '+351912345678'}), ['en-GB'], guarded);
    expect(button()).toBeNull();
  });

  it('is in European Portuguese', async () => {
    await show(phone({available: true, on: true}), ana(), ['pt-PT']);
    expect(button()?.textContent).toBe('Adicionar aos Contactos');
  });

  it('opens the screen with the record\'s values, shows that it is busy, and says it was saved', async () => {
    let finish: (value: 'saved' | 'cancelled') => void = () => undefined;
    const client = phone({available: true, on: true}, () => new Promise(resolve => { finish = resolve; }));
    const {onNotice, onError} = await show(client);
    await act(async () => button()?.click());
    expect(client.added).toEqual([contactFromRecord(person, ana())]);
    expect(button()?.disabled).toBe(true);
    expect(button()?.getAttribute('aria-busy')).toBe('true');
    expect(button()?.textContent).toBe('Opening Contacts…');
    await act(async () => finish('saved'));
    await settle();
    expect(button()?.disabled).toBe(false);
    // The name is isolated, so right-to-left text cannot reorder the sentence.
    expect(onNotice).toHaveBeenLastCalledWith('\u2068Ana Silva\u2069 was added to your Contacts.');
    expect(onError).toHaveBeenLastCalledWith('');
  });

  it('says nothing was added on Cancel', async () => {
    const {onNotice} = await show(phone({available: true, on: true}, async () => 'cancelled'), ana(), ['pt-PT']);
    await act(async () => button()?.click());
    await settle();
    expect(onNotice).toHaveBeenLastCalledWith('Nada foi adicionado aos seus Contactos.');
  });

  it('says why it could not, in each language', async () => {
    const cases: [string, string, string][] = [
      ['contacts_add.off', 'Add to Contacts was turned off for this workspace.', 'Adicionar aos Contactos foi desativado neste espaço de trabalho.'],
      ['contacts_add.value_not_on_record', 'This record changed since it was opened. Reload it and try again.', 'Este registo foi alterado desde que foi aberto. Recarregue-o e tente novamente.'],
      ['contacts_add.busy', 'A new contact is already open. Save or cancel it first.', 'Já está aberto um novo contacto. Guarde-o ou cancele-o primeiro.'],
      ['contacts_add.not_recorded', 'The contact was saved to your Contacts, but Limiara could not record it. Tell your workspace administrator.', 'O contacto foi guardado nos seus Contactos, mas o Limiara não conseguiu registar essa operação. Informe o administrador do espaço de trabalho.'],
      ['contacts_add.failed', 'Contacts could not be opened. Try again in a moment.', 'Não foi possível abrir os Contactos. Tente novamente dentro de momentos.'],
    ];
    for (const [code, english, portuguese] of cases) {
      for (const [preferred, message] of [[['en-GB'], english], [['pt-PT'], portuguese]] as const) {
        const {onError} = await show(phone({available: true, on: true}, async () => { throw new ContactAddError(code, ''); }), ana(), [...preferred]);
        await act(async () => button()?.click());
        await settle();
        expect(onError).toHaveBeenLastCalledWith(message);
        expect(button()?.disabled).toBe(false);
      }
    }
  });
});
