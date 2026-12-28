// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type CompositeResult, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {guidedCreatesFromApi, type CompositeCreate, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {LanguageProvider} from '../i18n';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

function object(apiName: string, label: string, fields: ObjectField[]): ObjectDescription {
  return {apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields};
}

function record(id: string, name: string, values: Record<string, unknown> = {}, related: Record<string, string> = {}): ObjectRecord {
  return {id, name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values, related};
}

const objects = [
  object('ex.service:request', 'Request', [field('ex.service:description', 'Description', 'long_text'), field('ex.service:account', 'Account', 'lookup'), field('ex.service:reported_by', 'Reported by', 'lookup'), field('ex.service:address', 'Address', 'address')]),
  object('ex.people:account', 'Account', [field('ex.people:kind', 'Kind', 'text')]),
  object('ex.people:contact', 'Contact', [field('ex.people:account', 'Account', 'lookup'), field('ex.people:mobile', 'Mobile', 'phone')]),
];

const guided = guidedCreatesFromApi([{
  id: 'ex.service:new_request',
  plugin: 'ex.service',
  label: 'New request',
  object: 'ex.service:request',
  steps: [
    {
      name: 'customer',
      kind: 'pick_or_create',
      title: 'Who is the customer?',
      objects: ['ex.people:account', 'ex.people:contact'],
      create_options: [{name: 'new_individual', label: 'New individual', records: [
        {name: 'account', object: 'ex.people:account', fields: ['name'], values: {'ex.people:kind': 'consumer'}},
        {name: 'contact', object: 'ex.people:contact', fields: ['name', 'ex.people:mobile'], values: {'ex.people:account': '@{account.id}'}},
      ]}],
      sets: [
        {field: 'ex.service:account', step: 'customer', part: 'account', from_fields: {'ex.people:contact': 'ex.people:account'}},
        {field: 'ex.service:reported_by', step: 'customer', part: 'id'},
      ],
    },
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name', 'ex.service:description']},
  ],
}])[0] as GuidedCreate;

let container: HTMLDivElement;
let root: Root;
let sent: CompositeCreate[][];
let answer: (operations: readonly CompositeCreate[]) => CompositeResult[];

function client(): ObjectsClient {
  return {
    ...createFixtureObjectsClient(),
    async describe(apiName) {
      const found = objects.find(item => item.apiName === apiName);
      if (!found) throw new ObjectsApiError('missing');
      return found;
    },
    async listRecords(apiName, query) {
      if (apiName !== 'ex.people:contact' || !query.search) return {records: [], nextCursor: null};
      return {records: [record('c1', 'Ana Silva', {'ex.people:account': 'a1'}, {a1: 'Ana & João Silva'})], nextCursor: null};
    },
    async composite(operations) {
      sent.push([...operations]);
      return answer(operations);
    },
  };
}

const flush = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
/** The page's text without the direction isolates around interpolated values. */
const text = () => (document.body.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const heading = () => document.querySelector('.ui-modal__header h2')?.textContent;
const button = (text: string) => {
  const found = Array.from(document.querySelectorAll('button')).find(item => item.textContent === text);
  if (!found) throw new Error(`no button ${text}`);
  return found;
};
const click = (element: HTMLElement) => act(async () => { element.click(); });
const input = (label: string): HTMLInputElement | HTMLTextAreaElement => {
  const found = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith(label));
  const control = found?.htmlFor ? document.getElementById(found.htmlFor) : found?.querySelector('input');
  if (!(control instanceof HTMLInputElement) && !(control instanceof HTMLTextAreaElement)) throw new Error(`no input ${label}`);
  return control;
};
const type = async (label: string, value: string) => {
  const control = input(label);
  const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set;
  await act(async () => { setter?.call(control, value); control.dispatchEvent(new Event('input', {bubbles: true})); });
};

async function open(props: Partial<Parameters<typeof GuidedCreateModal>[0]> = {}) {
  await act(async () => {
    root.render(<GuidedCreateModal client={client()} guided={guided} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} {...props} />);
  });
  await flush();
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  sent = [];
  answer = operations => operations.map((operation, index) => ({reference: operation.reference, record: record(`id${index}`, String(operation.values.name ?? 'Made'))}));
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

describe('guided create (ADR 0046)', () => {
  it('runs each step, then makes everything in one composite as the member confirms', async () => {
    const navigate = vi.fn();
    await open({onNavigate: navigate});
    expect(heading()).toBe('Who is the customer?');
    expect(text()).toContain('New request: step 1 of 3');

    // Nothing chosen: the step asks for a choice.
    await click(button('Next'));
    expect(text()).toContain('Choose one, or make a new one.');

    // A contact found by search shows their account, and picking them sets both.
    await type('Search', 'Ana');
    await wait(300);
    const result = document.querySelector<HTMLButtonElement>('.guided__result');
    expect(result?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Ana Silva');
    expect(result?.textContent?.replace(/[\u2068\u2069]/g, '')).toContain('Contact · Ana & João Silva');
    if (result) await click(result);
    expect(text()).toContain('Chosen: Ana Silva (Contact)');

    await click(button('Next'));
    expect(heading()).toBe("What's needed?");
    await click(button('Next'));
    expect(text()).toContain('Enter a value.');
    await type('Request name', 'Boiler leaking');
    await type('Description', 'Under the sink');
    await click(button('Next'));

    expect(heading()).toBe('Check and create');
    expect(sent).toHaveLength(0);
    expect(text()).toContain('Ana Silva (Contact)');
    expect(text()).toContain('Boiler leaking');

    await click(button('Create'));
    await flush();
    expect(sent).toEqual([[{method: 'create', reference: 'main', object: 'ex.service:request', values: {name: 'Boiler leaking', 'ex.service:description': 'Under the sink', 'ex.service:account': 'a1', 'ex.service:reported_by': 'c1'}}]]);
    expect(text()).toContain('Created: Boiler leaking');
    // The links afterwards include the customer picked, not only what was made.
    expect(Array.from(document.querySelectorAll('.guided__links a')).map(item => item.textContent)).toEqual(['Boiler leaking', 'Ana Silva']);
    const link = document.querySelector<HTMLAnchorElement>('.guided__links a');
    if (link) await click(link);
    expect(navigate).toHaveBeenCalledWith('/o/ex.service%3Arequest/id0');
  });

  it('makes a new customer from a create option', async () => {
    await open();
    await click(button('New individual'));
    await type('Account name', 'Ana & João Silva');
    await type('Contact name', 'Ana Silva');
    await type('Mobile', '912345678');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    expect(text()).toContain('To create: New individual');
    await click(button('Create'));
    await flush();
    expect(sent[0]?.map(operation => [operation.reference, operation.object, operation.values])).toEqual([
      ['r1', 'ex.people:account', {name: 'Ana & João Silva', 'ex.people:kind': 'consumer'}],
      ['r2', 'ex.people:contact', {name: 'Ana Silva', 'ex.people:mobile': '912345678', 'ex.people:account': '@{r1.id}'}],
      ['main', 'ex.service:request', {name: 'Leak', 'ex.service:account': '@{r1.id}', 'ex.service:reported_by': '@{r1.id}'}],
    ]);
  });

  it('opens the step that owns a failing record, with its error, and nothing is made', async () => {
    answer = operations => operations.map(operation => operation.reference === 'r2'
      ? {reference: operation.reference, error: new ObjectsApiError('invalid', 'validation.failed', [{field: 'ex.people:mobile', code: 'records.invalid', detail: 'enter a mobile number'}])}
      : {reference: operation.reference, error: new ObjectsApiError('conflict', operation.reference === 'main' ? 'composite.not_run' : 'composite.rolled_back')});
    await open();
    await click(button('New individual'));
    await type('Account name', 'Silva');
    await type('Contact name', 'Ana');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    await click(button('Create'));
    await flush();
    expect(heading()).toBe('Who is the customer?');
    expect(text()).toContain('Nothing was created. Check this step and try again.');
    expect(text()).toContain('enter a mobile number');
    // What was typed is still there.
    expect(input('Contact name').value).toBe('Ana');
  });

  it('names the field a step still needs', async () => {
    answer = operations => operations.map(operation => operation.reference === 'r2'
      ? {reference: operation.reference, error: new ObjectsApiError('invalid', 'validation.failed', [{field: 'ex.people:mobile', code: 'records.value_required', detail: 'Mobile is required'}])}
      : {reference: operation.reference, error: new ObjectsApiError('conflict', operation.reference === 'main' ? 'composite.not_run' : 'composite.rolled_back')});
    await open();
    await click(button('New individual'));
    await type('Account name', 'Silva');
    await type('Contact name', 'Ana');
    await click(button('Next'));
    await type('Request name', 'Leak');
    await click(button('Next'));
    await click(button('Create'));
    await flush();
    expect(text().replace(/[\u2068\u2069]/g, '')).toMatch(/Mobile[^:]*: This field is required\./);
  });

  it('always offers the full form, and asks before closing with what was entered', async () => {
    const full = vi.fn();
    const close = vi.fn();
    await open({onFullForm: full, onClose: close});
    await click(button('Use the full form'));
    expect(full).toHaveBeenCalledTimes(1);
    await click(button('New individual'));
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    expect(close).not.toHaveBeenCalled();
    expect(text()).toContain('Close without creating anything?');
    await click(button('Keep going'));
    expect(close).not.toHaveBeenCalled();
  });

  it('lets a required checkbox stay unticked, since false is a value', async () => {
    const flagged = guidedCreatesFromApi([{id: 'ex.service:flag', plugin: 'ex.service', label: 'Flag', object: 'ex.service:request', steps: [{name: 'work', kind: 'fields', title: 'Flags', fields: ['ex.service:urgent']}]}])[0] as GuidedCreate;
    objects[0]?.fields.push(field('ex.service:urgent', 'Urgent', 'boolean', {required: true}));
    try {
      await act(async () => {
        root.render(<GuidedCreateModal client={client()} guided={flagged} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} />);
      });
      await flush();
      await click(button('Next'));
      expect(heading()).toBe('Check and create');
    } finally {
      objects[0]?.fields.pop();
    }
  });

  it('goes back to the search from a create option', async () => {
    await open();
    await click(button('New individual'));
    expect(document.querySelector('input[type="search"]')).toBeNull();
    await click(button('Find an existing one instead'));
    expect(document.querySelector('input[type="search"]')).not.toBeNull();
  });

  it('asks a typed address in the member\'s country, without the map position', async () => {
    const where = guidedCreatesFromApi([{
      id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
      steps: [{name: 'property', kind: 'fields', title: 'Where is the work?', fields: ['name', 'ex.service:address'], fallback: true}],
    }])[0] as GuidedCreate;
    await act(async () => {
      root.render(<LanguageProvider preferred={['en-GB']}><GuidedCreateModal client={client()} guided={where} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></LanguageProvider>);
    });
    await flush();
    const country = document.querySelector<HTMLSelectElement>('select[autocomplete="country"]');
    expect(country?.value).toBe('GB');
    expect(text()).not.toContain('Latitude');
    await type('Request name', 'Boiler leaking');
    await type('Address line 1', '1 High Street');
    await type('Town or city', 'Bath');
    await click(button('Next'));
    await click(button('Create'));
    expect(sent[0]?.[0]?.values['ex.service:address']).toEqual({line1: '1 High Street', locality: 'Bath', country: 'GB'});
  });

  it('keeps no country when the member chooses none, across steps', async () => {
    const where = guidedCreatesFromApi([{
      id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
      steps: [{name: 'property', kind: 'fields', title: 'Where is the work?', fields: ['name', 'ex.service:address'], fallback: true}],
    }])[0] as GuidedCreate;
    await act(async () => {
      root.render(<LanguageProvider preferred={['en-GB']}><GuidedCreateModal client={client()} guided={where} onClose={() => undefined} onFullForm={() => undefined} onNavigate={() => undefined} /></LanguageProvider>);
    });
    await flush();
    const country = document.querySelector<HTMLSelectElement>('select[autocomplete="country"]');
    if (!country) throw new Error('no country');
    await act(async () => { country.value = ''; country.dispatchEvent(new Event('change', {bubbles: true})); });
    expect(country.value).toBe('');
    // The choice outlives leaving the step and coming back.
    await type('Request name', 'Boiler leaking');
    await click(button('Next'));
    await click(button('Back'));
    expect(document.querySelector<HTMLSelectElement>('select[autocomplete="country"]')?.value).toBe('');
    await type('Address line 1', '1 High Street');
    await click(button('Next'));
    await click(button('Create'));
    expect(sent[0]?.[0]?.values['ex.service:address']).toEqual({line1: '1 High Street'});
  });

  it('offers the full form when the objects cannot be described', async () => {
    const full = vi.fn();
    await act(async () => {
      root.render(<GuidedCreateModal client={{...client(), describe: async () => { throw new ObjectsApiError('unavailable'); }}} guided={guided} onClose={() => undefined} onFullForm={full} onNavigate={() => undefined} />);
    });
    await flush();
    expect(text()).toContain('This could not be opened.');
    await click(button('Use the full form'));
    expect(full).toHaveBeenCalled();
  });

  it('counts a create option\'s fixed values in what it shows and requires (ADR 0045 E5)', async () => {
    const kind = field('ex.people:kind', 'Kind', 'picklist', {options: [{value: 'consumer', label: 'Consumer', active: true, default: true}, {value: 'business', label: 'Business', active: true, default: false}]});
    const company = field('ex.people:company', 'Company number', 'text', {required: true, shownFor: {field: 'ex.people:kind', values: ['business']}});
    const account = object('ex.people:account', 'Account', [kind, company]);
    const business = guidedCreatesFromApi([{
      id: 'ex.service:new_job', plugin: 'ex.service', label: 'New job', object: 'ex.service:request',
      steps: [{name: 'customer', kind: 'pick_or_create', title: 'Who is the customer?', objects: ['ex.people:account'],
        create_options: [{name: 'new_business', label: 'New business', records: [{name: 'account', object: 'ex.people:account', fields: ['name', 'ex.people:company'], values: {'ex.people:kind': 'business'}}]}],
        sets: [{field: 'ex.service:account', step: 'customer', part: 'id'}]}],
    }])[0] as GuidedCreate;
    const base = client();
    await open({guided: business, client: {...base, describe: async apiName => apiName === 'ex.people:account' ? account : base.describe(apiName)}});
    await click(button('New business'));
    // The option makes a business, so the company number is asked, and required.
    expect(text()).toContain('Company number');
    await type('Account name', 'Silva Lda');
    await click(button('Next'));
    expect(heading()).toBe('Who is the customer?');
    expect(text()).toContain('Enter a value.');
  });
});
