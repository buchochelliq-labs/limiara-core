// @vitest-environment happy-dom
import {IDBFactory} from 'fake-indexeddb';
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type CompositeResult, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {guidedCreatesFromApi, type CompositeCreate, type GuidedCreate} from './guided';
import {GuidedCreateModal} from './GuidedCreate';
import {readGuidedDraft, restoreGuidedSteps} from './guidedDraft';
import {BrowserDraftDatabase} from '../drafts/browserStore';
import {deriveWorkspaceKey, importBrowserKey} from '../drafts/crypto';
import {createDraftsFor, parseKey} from '../drafts/lists';
import {DraftsContext, type DraftRuntime} from '../drafts/runtime';
import {serialiseKey, type DraftStore, type GuidedDraft, type StoredDraft} from '../drafts/types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const user = {id: 'u1', name: 'Hannah'};
const member = '018f0000-0000-7000-8000-000000000101';
const workspace = '018f0000-0000-7000-8000-000000000001';
const contribution = {store: 'browser' as const, expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576};

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}
function object(apiName: string, label: string, fields: ObjectField[]): ObjectDescription {
  return {apiName, label, pluralLabel: `${label}s`, description: null, origin: 'plugin', keyPrefix: 'a00', nameLabel: `${label} name`, inNavigation: true, sharingModel: 'private', grantHierarchy: false, trackHistory: false, notesEnabled: true, pathField: null, version: 1, access, fields};
}
function record(id: string, name: string, values: Record<string, unknown> = {}): ObjectRecord {
  return {id, name, owner: user, createdAt: '2026-12-01T09:00:00Z', createdBy: user, updatedAt: '2026-12-01T09:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values, related: {}};
}

const objects = [
  object('ex.service:request', 'Request', [field('ex.service:description', 'Description', 'long_text'), field('ex.service:account', 'Account', 'lookup'), field('ex.service:reported_by', 'Reported by', 'lookup')]),
  object('ex.people:account', 'Account', [field('ex.people:kind', 'Kind', 'text')]),
  object('ex.people:contact', 'Contact', [field('ex.people:account', 'Account', 'lookup'), field('ex.people:mobile', 'Mobile', 'phone'), field('ex.people:vip', 'VIP', 'boolean')]),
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

/** Two options that both make a record called "contact", asking different fields. */
const twoOptions = guidedCreatesFromApi([{
  id: 'ex.service:new_request', plugin: 'ex.service', label: 'New request', object: 'ex.service:request',
  steps: [
    {name: 'customer', kind: 'pick_or_create', title: 'Who is the customer?', objects: ['ex.people:contact'], create_options: [
      {name: 'quick', label: 'Just a name', records: [{name: 'contact', object: 'ex.people:contact', fields: ['name']}]},
      {name: 'full', label: 'With a mobile', records: [{name: 'contact', object: 'ex.people:contact', fields: ['name', 'ex.people:mobile']}]},
    ], sets: [{field: 'ex.service:reported_by', step: 'customer', part: 'id'}]},
    {name: 'work', kind: 'fields', title: "What's needed?", fields: ['name']},
  ],
}])[0] as GuidedCreate;

/** Ana as she is now: renamed since she was picked. */
const ana = record('c1', 'Ana Silva Costa', {'ex.people:account': 'a1'});
let sent: CompositeCreate[][];

function client(overrides: Partial<ObjectsClient> = {}): ObjectsClient {
  return {
    ...createFixtureObjectsClient(),
    async describe(apiName) {
      const found = objects.find(item => item.apiName === apiName);
      if (!found) throw new ObjectsApiError('missing');
      return found;
    },
    async getRecord(apiName, id) {
      if (apiName === 'ex.people:contact' && id === 'c1') return ana;
      throw new ObjectsApiError('missing');
    },
    async listRecords(apiName, query) {
      if (apiName !== 'ex.people:contact' || !query.search) return {records: [], nextCursor: null};
      return {records: [record('c1', 'Ana Silva', {'ex.people:account': 'a1'})], nextCursor: null};
    },
    async composite(operations): Promise<CompositeResult[]> {
      sent.push([...operations]);
      return operations.map((operation, index) => ({reference: operation.reference, record: record(`id${index}`, String(operation.values.name ?? 'Made'))}));
    },
    ...overrides,
  };
}

const asked = (target: GuidedCreate['steps'][number], option?: string, name?: string) => {
  const made = target.createOptions.find(entry => entry.name === option)?.records.find(entry => entry.name === name);
  return made ? ['name', ...made.fields.filter(item => item !== 'name')] : [];
};
const described = Object.fromEntries(objects.map(item => [item.apiName, item]));

describe('guided create drafts: reading and restoring (ADR 0046 §1, ADR 0036 §5)', () => {
  it('keys a guided draft apart from the full form, and reads every other key as before', () => {
    const plain = {kind: 'create' as const, object: 'ex.service:request', draft: 'd1'};
    expect(serialiseKey(plain)).toBe(JSON.stringify(['create', 'ex.service:request', 'd1', null, null, null, null]));
    const key = {...plain, draft: 'd2', guided: 'ex.service:new_request'};
    expect(parseKey(serialiseKey(key))).toEqual(key);
    const drafts = [plain, key].map(item => ({meta: {key: serialiseKey(item)}}) as StoredDraft);
    expect(createDraftsFor(drafts, 'ex.service:request').map(item => item.meta.key)).toEqual([serialiseKey(plain)]);
    expect(createDraftsFor(drafts, 'ex.service:request', undefined, undefined, 'ex.service:new_request').map(item => item.meta.key)).toEqual([serialiseKey(key)]);
  });

  it('reads only a well-formed guided part', () => {
    const good: GuidedDraft = {id: 'ex.service:new_request', step: 'work', steps: {customer: {mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana'}}}, names: {}, countries: []};
    expect(readGuidedDraft(good)).toEqual(good);
    for (const bad of [null, 'x', {...good, steps: []}, {...good, steps: {customer: {mode: 'run'}}}, {...good, steps: {customer: {mode: 'new', values: {f: {nested: true}}}}}, {...good, countries: [1]}, {...good, step: 7}]) {
      expect(readGuidedDraft(bad)).toBeNull();
    }
  });

  it('re-reads a picked record, keeps only what a step still asks, and names what it drops', async () => {
    const restored = await restoreGuidedSteps({client: client(), guided, described, asked, saved: {
      id: guided.id, step: 'work', names: {}, countries: [],
      steps: {customer: {mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana Silva'}}},
    }});
    expect(restored.index).toBe(1);
    expect(restored.states.customer).toEqual({mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana Silva Costa', values: {'ex.people:account': 'a1'}}});
    expect(restored.dropped).toEqual({named: [], unnamed: 0});

    const option = await restoreGuidedSteps({client: client(), guided, described, asked, saved: {
      id: guided.id, step: 'gone', names: {}, countries: [],
      steps: {
        customer: {mode: 'create', option: 'new_individual', records: {
          account: {name: 'Ana & João Silva'},
          contact: {name: 'Ana Silva', 'ex.people:mobile': '+351 912 345 678', 'ex.people:vip': true, 'ex.people:secret': 'x'},
        }},
        removed: {mode: 'new', values: {}},
      },
    }});
    expect(option.index).toBe(0);
    expect(option.states.customer).toEqual({mode: 'create', option: 'new_individual', drafts: {
      account: {name: 'Ana & João Silva'},
      contact: {name: 'Ana Silva', 'ex.people:mobile': '+351 912 345 678'},
    }});
    // VIP is not asked by the option; a field that is gone, and a step that is gone, are not named.
    expect(option.dropped).toEqual({named: ['VIP'], unnamed: 2});
  });

  it('drops a pick the member can no longer read, or an option no longer offered, and keeps the draft on a network failure', async () => {
    const steps = {customer: {mode: 'pick' as const, record: {object: 'ex.people:contact', id: 'c9', name: 'Gone'}}};
    const dropped = await restoreGuidedSteps({client: client(), guided, described, asked, saved: {id: guided.id, step: 'customer', names: {}, countries: [], steps}});
    expect(dropped.states).toEqual({});
    expect(dropped.dropped.named).toEqual(['Who is the customer?']);
    const withdrawn = await restoreGuidedSteps({client: client(), guided, described, asked, saved: {id: guided.id, step: 'customer', names: {}, countries: [], steps: {customer: {mode: 'create', option: 'new_business', records: {}}}}});
    expect(withdrawn.dropped.named).toEqual(['Who is the customer?']);
    const offline = client({async getRecord() { throw new ObjectsApiError('unavailable'); }});
    await expect(restoreGuidedSteps({client: offline, guided, described, asked, saved: {id: guided.id, step: 'customer', names: {}, countries: [], steps: {customer: {mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana'}}}}})).rejects.toThrow();
  });
});

describe('guided create drafts in the wizard', () => {
  let container: HTMLDivElement;
  let root: Root;
  let store: DraftStore;
  let runtime: DraftRuntime;

  beforeEach(async () => {
    const key = await deriveWorkspaceKey(await importBrowserKey(new Uint8Array(32).fill(7)), workspace);
    store = await new BrowserDraftDatabase(new IDBFactory()).store(member, workspace, key, contribution, 'tab-a');
    runtime = {status: 'ready', store, contribution, member, workspace};
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    sent = [];
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  const text = () => (document.body.textContent ?? '').replace(/[\u2068\u2069]/g, '');
  const until = async (check: () => boolean, what: string) => {
    for (let attempt = 0; attempt < 200; attempt += 1) {
      if (check()) return;
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
    }
    throw new Error(`timed out waiting for ${what}: ${text()}`);
  };
  const button = (name: string) => {
    const found = Array.from(document.querySelectorAll('button')).find(item => item.textContent?.trim() === name);
    if (!found) throw new Error(`no button ${name}: ${text()}`);
    return found;
  };
  const click = (element: HTMLElement) => act(async () => { element.click(); });
  const type = async (label: string, value: string) => {
    const found = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith(label));
    const control = found?.htmlFor ? document.getElementById(found.htmlFor) : null;
    if (!(control instanceof HTMLInputElement) && !(control instanceof HTMLTextAreaElement)) throw new Error(`no input ${label}`);
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(control), 'value')?.set;
    await act(async () => { setter?.call(control, value); control.dispatchEvent(new Event('input', {bubbles: true})); });
  };
  const open = async (onClose = () => undefined, using = client(), journey = guided) => {
    await act(async () => {
      root.render(<DraftsContext.Provider value={runtime}><GuidedCreateModal client={using} guided={journey} onClose={onClose} onFullForm={() => undefined} onNavigate={() => undefined} /></DraftsContext.Provider>);
    });
  };

  it('keeps what was entered as a draft, continues it where the member was, and deletes it once created', async () => {
    const onClose = vi.fn();
    await open(onClose);
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await type('Search', 'Ana');
    await until(() => document.querySelector('.guided__result') !== null, 'a result');
    await click(document.querySelector<HTMLButtonElement>('.guided__result') as HTMLButtonElement);
    await click(button('Next'));
    await type('Request name', 'Boiler leaking');

    // Closing keeps it as a draft, on the member's say.
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Keep what you entered as a draft?'), 'the keep question');
    await click(button('Keep draft'));
    expect(onClose).toHaveBeenCalled();
    const [kept] = await store.list();
    expect(kept?.document.key).toMatchObject({kind: 'create', object: 'ex.service:request', guided: guided.id});
    expect(kept?.document.fields.name?.value).toBe('Boiler leaking');
    expect(kept?.document.guided).toEqual({id: guided.id, step: 'work', steps: {customer: {mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana Silva'}}}, names: {}, countries: []});

    // Opening again offers it; continuing opens on the step the member was on, with Ana as she is now.
    await act(async () => root.unmount());
    root = createRoot(container);
    await open();
    await until(() => text().includes('1 unsaved draft'), 'the offer');
    await click(button('Continue'));
    await until(() => text().includes("What's needed?") && text().includes('step 2 of 3'), 'the restored step');
    await click(button('Next'));
    expect(text()).toContain('Ana Silva Costa');
    await click(button('Create'));
    await until(() => sent.length === 1, 'the composite');
    expect(sent[0]?.[0]?.values).toMatchObject({name: 'Boiler leaking', 'ex.service:reported_by': 'c1', 'ex.service:account': 'a1'});
    await until(() => text().includes('Created'), 'done');
    expect(await store.list()).toEqual([]);
  });

  it('goes back to a step whose answer was dropped before creating a continued draft', async () => {
    await open();
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await type('Search', 'Ana');
    await until(() => document.querySelector('.guided__result') !== null, 'a result');
    await click(document.querySelector<HTMLButtonElement>('.guided__result') as HTMLButtonElement);
    await click(button('Next'));
    await type('Request name', 'Boiler leaking');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Keep what you entered as a draft?'), 'the keep question');
    await click(button('Keep draft'));

    // Ana is no longer readable by the time the draft is continued.
    await act(async () => root.unmount());
    root = createRoot(container);
    await open(undefined, client({async getRecord() { throw new ObjectsApiError('denied'); }}));
    await until(() => text().includes('1 unsaved draft'), 'the offer');
    await click(button('Continue'));
    await until(() => text().includes("What's needed?") && text().includes('Not restored: Who is the customer?'), 'the restored step');
    await click(button('Next'));
    await click(button('Create'));
    await until(() => text().includes('step 1 of 3'), 'the dropped step');
    expect(sent).toEqual([]);
  });

  const keepAnaDraft = async () => {
    await open();
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await type('Search', 'Ana');
    await until(() => document.querySelector('.guided__result') !== null, 'a result');
    await click(document.querySelector<HTMLButtonElement>('.guided__result') as HTMLButtonElement);
    await click(button('Next'));
    await type('Request name', 'Boiler leaking');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Keep what you entered as a draft?'), 'the keep question');
    await click(button('Keep draft'));
    await act(async () => root.unmount());
    root = createRoot(container);
  };

  it('keeps the draft as it is when an object around the main one fails to describe for a moment', async () => {
    await keepAnaDraft();
    const flaky = client();
    await open(undefined, {...flaky, async describe(apiName, signal) {
      if (apiName === 'ex.people:contact') throw new ObjectsApiError('unavailable');
      return flaky.describe(apiName, signal);
    }});
    await until(() => text().includes('1 unsaved draft'), 'the offer');
    await click(button('Continue'));
    await until(() => text().includes('could not be checked'), 'the blocked draft');
    const [kept] = await store.list();
    expect(kept?.document.guided?.steps.customer).toEqual({mode: 'pick', record: {object: 'ex.people:contact', id: 'c1', name: 'Ana Silva'}});
  });

  it('does not offer to keep a draft whose latest changes could not be written', async () => {
    await open();
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await type('Search', 'Ana');
    await until(() => document.querySelector('.guided__result') !== null, 'a result');
    await click(document.querySelector<HTMLButtonElement>('.guided__result') as HTMLButtonElement);
    await click(button('Next'));
    await until(() => text().includes('Draft saved'), 'the first save');
    vi.spyOn(store, 'put').mockResolvedValue({ok: false, reason: 'failed'});
    await type('Request name', 'Boiler leaking');
    await until(() => text().includes('Draft not saved'), 'the failed save shown');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Close without creating anything?'), 'the close question');
    expect(text()).not.toContain('Keep what you entered as a draft?');
  });

  it("restores a create option's values against that option's own fields", async () => {
    await open(undefined, client(), twoOptions);
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await click(button('With a mobile'));
    await type('Contact name', 'Ana Silva');
    await type('Mobile', '+351 912 345 678');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Keep what you entered as a draft?'), 'the keep question');
    await click(button('Keep draft'));
    await act(async () => root.unmount());
    root = createRoot(container);
    await open(undefined, client(), twoOptions);
    await until(() => text().includes('1 unsaved draft'), 'the offer');
    await click(button('Continue'));
    await until(() => text().includes('Contact name'), 'the restored option');
    const mobile = Array.from(document.querySelectorAll('label')).find(item => item.textContent?.startsWith('Mobile'));
    expect((document.getElementById(mobile?.htmlFor ?? '') as HTMLInputElement | null)?.value).toBe('+351 912 345 678');
    expect(text()).not.toContain('Not restored');
  });

  it('closes without asking about a draft when nothing was entered, and keeps none', async () => {
    const onClose = vi.fn();
    await open(onClose);
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    expect(onClose).toHaveBeenCalled();
    expect(await store.list()).toEqual([]);
  });

  it('discards the draft when the member chooses to', async () => {
    await open();
    await until(() => text().includes('Who is the customer?'), 'the first step');
    await click(button('New individual'));
    await type('Account name', 'Ana & João Silva');
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close') as HTMLButtonElement);
    await until(() => text().includes('Keep what you entered as a draft?'), 'the keep question');
    await click(button('Discard'));
    await until(() => true, 'settle');
    expect(await store.list()).toEqual([]);
  });
});
