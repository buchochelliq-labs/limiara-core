// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider, loadMessages} from '../i18n';
import {createFixtureObjectsClient, type ObjectsClient} from '../objects/api';
import {ObjectRecordPage, RecordForm} from '../objects/ObjectPages';
import {DraftsPage, keptText, ReturnedEditsNotice, type KeptWords} from './DraftsPage';
import {returnedDraftFor} from './lists';
import {HostDraftStore} from './hostStore';
import {createDraftRuntime, DraftsContext, type DraftRuntime} from './runtime';
import type {DraftDocument, DraftKey} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const member = '018f0000-0000-7000-8000-000000000101';
const workspace = '018f0000-0000-7000-8000-000000000001';
const apollo = '0000000000000001';
const editKey: DraftKey = {kind: 'edit', object: 'custom:project', record: apollo};
const contribution = {store: 'host' as const, expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576};

type Row = {id: string; key: string; kind: string; object: string; changed_at: number; revision: number; writer: string; size: number; document: unknown};

/**
 * The bridge's draft routes, as `crates/platform-device/src/drafts.rs`
 * answers them, for one member: notices are read with GET and
 * acknowledged with POST, and `refuseDelete` answers deletes as a locked
 * lease does.
 */
function fakeBridge(rows: Row[] = [], notices: {expired: number; kept: number; dropped?: number; returned?: number; unrestored?: number} = {expired: 0, kept: 0}, options: {refuseDelete?: boolean} = {}) {
  const calls: string[] = [];
  const answer = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET';
    calls.push(`${method} ${url}`);
    const base = `/api/v1/workspaces/${workspace}/drafts`;
    if (!url.startsWith(base)) return answer(404, {code: 'workspace.not_found'});
    const rest = url.slice(base.length);
    if (rest === '' && method === 'GET') return answer(200, {data: rows});
    if (rest === '' && method === 'DELETE') { rows.splice(0); return answer(204); }
    if (rest === '/sweep') return answer(200, {expired: 0});
    if (rest === '/notices' && method === 'GET') return answer(200, {dropped: 0, ...notices});
    if (rest === '/notices') {
      const seen = JSON.parse(String(init?.body)) as {expired?: number; kept?: number; dropped?: number; returned?: number; unrestored?: number};
      if (notices.unrestored !== undefined) notices.unrestored = Math.max(0, notices.unrestored - (seen.unrestored ?? 0));
      if (notices.returned !== undefined) notices.returned = Math.max(0, notices.returned - (seen.returned ?? 0));
      notices.expired = Math.max(0, notices.expired - (seen.expired ?? 0));
      notices.kept = Math.max(0, notices.kept - (seen.kept ?? 0));
      if (notices.dropped !== undefined) notices.dropped = Math.max(0, notices.dropped - (seen.dropped ?? 0));
      return answer(200, {dropped: 0, ...notices});
    }
    const id = decodeURIComponent(rest.slice(1));
    const found = rows.find(row => row.id === id);
    if (method === 'GET') return found ? answer(200, found) : answer(404, {code: 'drafts.not_found'});
    if (method === 'DELETE') {
      if (options.refuseDelete) return answer(409, {code: 'sync.lease_expired'});
      if (found) rows.splice(rows.indexOf(found), 1);
      return answer(204);
    }
    const body = JSON.parse(String(init?.body)) as {key: string; kind: string; object: string; document: unknown; expected_revision: number; writer: string};
    if (found && found.revision !== body.expected_revision) return answer(409, {code: 'drafts.revision_conflict'});
    if (!found && rows.length >= 50) return answer(422, {code: 'drafts.limit'});
    const row: Row = {id, key: body.key, kind: body.kind, object: body.object, changed_at: Date.now(), revision: (found?.revision ?? 0) + 1, writer: body.writer, size: JSON.stringify(body.document).length, document: body.document};
    if (found) Object.assign(found, row); else rows.push(row);
    return answer(200, row);
  }) as unknown as typeof fetch;
  return {fetcher, calls, rows, notices};
}

function editDraft(code: string): DraftDocument {
  return {format: 1, key: editKey, object: 'custom:project', objectLabel: 'Project', record: {id: apollo, version: 1, name: 'Apollo'}, fields: {'custom:code': {start: 'AP-1', value: code, type: 'text'}}, startedAt: Date.now(), changedAt: Date.now()};
}

const editRow = (code: string): Row => ({id: '018f0000-0000-7000-8000-00000000d001', key: JSON.stringify(['edit', 'custom:project', apollo]), kind: 'edit', object: 'custom:project', changed_at: Date.now(), revision: 1, writer: 'tab-b', size: 100, document: editDraft(code)});

const keptRow = (id = '018f0000-0000-7000-8000-00000000c001'): Row => ({
  id,
  key: '["kept","custom:visit","0000000000000009"]',
  kind: 'kept',
  object: 'custom:visit',
  changed_at: Date.now(),
  revision: 1,
  writer: 'replica',
  size: 200,
  document: {
    format: 1,
    key: {kind: 'kept', object: 'custom:visit', record: '0000000000000009'},
    object: 'custom:visit',
    objectLabel: 'Visit',
    fields: {},
    kept: {reason: 'access_lost', values: {
      notes: {label: null, type: 'long_text', value: '<b>Gate code 4411</b>; client wants a call first'},
      'custom:arrived': {label: 'Arrived', type: 'boolean', value: true},
      'custom:visit_on': {label: 'Visit on', type: 'date', value: '2026-12-23'},
      'custom:outcome': {label: 'Outcome', type: 'picklist', value: 'needs_parts', options: {needs_parts: 'Needs parts'}},
      'custom:site': {label: 'Site', type: 'lookup', value: 'sit0000000000042'},
    }},
    startedAt: Date.now(),
    changedAt: Date.now(),
  },
});

/** A change handed back because the member may no longer change the field (ADR 0024 §3): the record is still theirs to read. */
const returnedRow = (id = '018f0000-0000-7000-8000-00000000c0f1'): Row => ({
  id,
  key: '["kept","custom:visit","0000000000000009","not_writable"]',
  kind: 'kept',
  object: 'custom:visit',
  changed_at: Date.now(),
  revision: 1,
  writer: 'replica',
  size: 120,
  document: {
    format: 1,
    key: {kind: 'kept', object: 'custom:visit', record: '0000000000000009'},
    object: 'custom:visit',
    objectLabel: 'Visit',
    fields: {},
    kept: {reason: 'not_writable', values: {'custom:outcome': {label: 'Outcome', type: 'picklist', value: 'needs_parts', options: {needs_parts: 'Needs parts'}}}},
    startedAt: Date.now(),
    changedAt: Date.now(),
  },
});

const words: KeptWords = {yes: 'Yes', no: 'No', record: 'A record'};
/** Text without the isolates quoted values carry for right-to-left text. */
const plain = (value: string | null | undefined) => (value ?? '').replace(/[\u2066-\u2069]/g, '');

describe('the device draft store', () => {
  it('writes, reads and discards drafts through the bridge, with the browser store\'s refusals', async () => {
    const bridge = fakeBridge();
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const id = '018f0000-0000-7000-8000-00000000d001';
    expect((await store.put(id, editDraft('AP-2'), 0)).ok).toBe(true);
    expect(await store.put(id, editDraft('AP-3'), 0)).toEqual({ok: false, reason: 'other_tab'});
    expect((await store.put(id, editDraft('AP-3'), 1)).ok).toBe(true);
    const [draft] = await store.list();
    expect(draft?.document.fields['custom:code']?.value).toBe('AP-3');
    expect(draft?.meta.kind).toBe('edit');
    // The member is the bridge's signed-in member: no request names one.
    expect(bridge.calls.every(call => !call.includes(member))).toBe(true);
    // A form never writes the device's own kind.
    const kept = {...editDraft('x'), key: {kind: 'kept', object: 'custom:visit', record: '9'} as DraftKey};
    expect(await store.put('018f0000-0000-7000-8000-00000000d002', kept, 0)).toEqual({ok: false, reason: 'failed'});
    await store.delete(id);
    expect(await store.get(id)).toBeNull();
  });

  it('refuses a document over the limit before it reaches the bridge', async () => {
    const bridge = fakeBridge();
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const huge = editDraft('x'.repeat(1_048_577));
    expect(await store.put('018f0000-0000-7000-8000-00000000d003', huge, 0)).toEqual({ok: false, reason: 'too_large'});
    expect(bridge.calls.some(call => call.startsWith('PUT'))).toBe(false);
  });

  it('drops a document it cannot read and counts it', async () => {
    const bridge = fakeBridge([{...keptRow(), id: 'bad', document: {format: 9}}]);
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    expect(await store.list()).toEqual([]);
    expect(bridge.rows).toEqual([]);
    expect((await store.takeNotices()).dropped).toBe(1);
  });

  it('acknowledges only the counts it was asked for, after reading them', async () => {
    const bridge = fakeBridge([], {expired: 2, kept: 1});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    expect(await store.takeNotices(['expired', 'dropped'])).toEqual({expired: 2, dropped: 0, kept: 0, changes: 0, returned: 0, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 1});
    expect(await store.takeNotices()).toEqual({expired: 0, dropped: 0, kept: 1, changes: 0, returned: 0, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 0});
  });

  it('reads the device’s count of changes that went with a field, apart from drafts it could not read', async () => {
    const bridge = fakeBridge([{...keptRow(), id: 'bad', document: {format: 9}}], {expired: 0, kept: 1, dropped: 3});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    await store.list();
    // A form's prompt shows it, and leaves the kept count for the Drafts page.
    expect(await store.takeNotices(['expired', 'dropped', 'changes'])).toEqual({expired: 0, dropped: 1, kept: 0, changes: 3, returned: 0, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 1, dropped: 0});
    // Shown once.
    expect(await store.takeNotices()).toEqual({expired: 0, dropped: 0, kept: 1, changes: 0, returned: 0, unrestored: 0});
  });

  it('leaves the device’s count for the next reader when it was not asked for', async () => {
    const bridge = fakeBridge([], {expired: 1, kept: 0, dropped: 2});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    expect(await store.takeNotices(['expired'])).toEqual({expired: 1, dropped: 0, kept: 0, changes: 0, returned: 0, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 0, dropped: 2});
  });

  it('reads the count of records whose changes were handed back, and leaves it when a form asks for the others', async () => {
    const bridge = fakeBridge([], {expired: 1, kept: 0, returned: 2});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    expect(await store.takeNotices(['expired', 'dropped', 'changes'])).toEqual({expired: 1, dropped: 0, kept: 0, changes: 0, returned: 0, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 0, returned: 2});
    expect(await store.takeNotices()).toEqual({expired: 0, dropped: 0, kept: 0, changes: 0, returned: 2, unrestored: 0});
    expect(bridge.notices).toEqual({expired: 0, kept: 0, returned: 0});
    // Shown once.
    expect((await store.takeNotices()).returned).toBe(0);
  });

  it('sends no such count to a device that has none', async () => {
    const bridge = fakeBridge([], {expired: 1, kept: 0});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    await store.takeNotices();
    const sent = (bridge.fetcher as unknown as {mock: {calls: [string, RequestInit?][]}}).mock.calls.filter(([, init]) => init?.method === 'POST').map(([, init]) => String(init?.body));
    expect(sent).toEqual([JSON.stringify({expired: 1, kept: 0, dropped: 0})]);
  });

  it('is what a host contribution builds, without a browser key', async () => {
    const bridge = fakeBridge();
    const runtime = await createDraftRuntime({contribution, member, workspace, drafts: null, fetcher: bridge.fetcher});
    expect(runtime?.status).toBe('ready');
    expect(bridge.calls.some(call => call.includes('draft-key'))).toBe(false);
  });
});

describe('kept values as text', () => {
  it('formats by the type they were kept with, never as markup', () => {
    expect(keptText({type: 'text', value: 'a'}, words)).toBe('a');
    expect(keptText({type: 'boolean', value: false}, {...words, no: 'Não'})).toBe('Não');
    expect(keptText({type: 'date', value: '2026-12-23'}, words, 'en-GB')).toBe('23 December 2026');
    expect(keptText({type: 'date', value: '2026-12-23'}, words, 'pt-PT')).toBe('23 de dezembro de 2026');
    expect(keptText({type: 'date_time', value: '2026-12-23T10:00:00Z'}, words, 'en-GB')).not.toContain('T10');
    expect(keptText({type: 'picklist', value: 'needs_parts', options: {needs_parts: 'Needs parts'}}, words)).toBe('Needs parts');
    expect(keptText({type: 'multi_picklist', value: ['a', 'b'], options: {a: 'Alpha', b: 'Beta'}}, words)).toBe('Alpha, Beta');
    expect(keptText({type: 'lookup', value: 'sit0000000000042'}, words)).toBe('A record');
    expect(keptText({type: 'related_to', value: 'per0000000000001'}, words)).toBe('A record');
    expect(keptText({type: 'address', value: {line1: 'Rua Augusta 12', locality: 'Lisboa', postcode: '1100-053', country: 'PT'}}, words, 'pt-PT')).toContain('Rua Augusta 12');
    expect(keptText({type: 'address', value: {line1: 'Rua Augusta 12', locality: 'Lisboa', postcode: '1100-053', country: 'PT'}}, words, 'pt-PT')).toContain('Lisboa');
    expect(keptText({type: 'text_list', value: ['x', 'y']}, words)).toBe('x, y');
    expect(keptText({type: 'text', value: null}, words)).toBe('');
  });
});

describe('the Drafts page on a device', () => {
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

  const text = () => plain(container.textContent);
  async function until(check: () => boolean) {
    for (let attempt = 0; attempt < 200 && !check(); attempt += 1) {
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
    }
    expect(check()).toBe(true);
  }
  const buttons = () => Array.from(container.querySelectorAll('button'));
  const named = (name: string) => buttons().find(button => button.getAttribute('aria-label') === name);
  const labelled = (label: string) => buttons().find(button => button.textContent?.trim() === label);

  async function renderPage(bridge: ReturnType<typeof fakeBridge>, focusDraft?: string) {
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const describe = vi.spyOn(client, 'describe');
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} focusDraft={focusDraft} /></DraftsContext.Provider>));
    return {describe, runtime, client};
  }

  it('shows only what the member typed, formatted as text, and discards it once confirmed', async () => {
    const bridge = fakeBridge([keptRow()], {expired: 0, kept: 1});
    const {describe} = await renderPage(bridge);
    await until(() => text().includes('Unsent changes to a record you no longer have (Visit)'));
    expect(text()).toContain('1 record is no longer available to you.');
    expect(text()).not.toMatch(/office/i);
    expect(text()).toContain('Notes<b>Gate code');
    expect(text()).toContain('ArrivedYes');
    expect(text()).toContain('OutcomeNeeds parts');
    expect(text()).toContain('SiteA record');
    expect(text()).not.toContain('sit0000000000042');
    expect(text()).not.toContain('needs_parts');
    expect(text()).not.toContain('2026-12-23');
    // Values are inert text, never markup.
    expect(container.querySelector('dd b')).toBeNull();
    expect(text()).toContain('<b>Gate code 4411</b>; client wants a call first');
    // The record is gone: it is never looked up, and there is nothing to open.
    expect(describe).not.toHaveBeenCalled();
    expect(labelled('Open')).toBeUndefined();
    // Default-sized controls, not the small ones.
    expect(labelled('Copy text')?.className).not.toContain('ui-button--small');
    const discard = named('Discard your unsent changes (Visit)');
    expect(discard?.className).not.toContain('ui-button--small');
    // Discard asks first; nothing is deleted until the member confirms.
    await act(async () => { discard?.click(); });
    expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain('Discard your unsent changes to this record');
    expect(bridge.rows).toHaveLength(1);
    await act(async () => { labelled('Cancel')?.click(); });
    expect(bridge.rows).toHaveLength(1);
    await act(async () => { named('Discard your unsent changes (Visit)')?.click(); });
    const confirm = Array.from(container.querySelectorAll('[role="alertdialog"] button')).find(button => button.textContent === 'Discard') as HTMLButtonElement | undefined;
    await act(async () => { confirm?.click(); });
    await until(() => bridge.rows.length === 0);
    await until(() => !text().includes('Gate code'));
  });

  it('tells once of records restored here that did not come back, on the Drafts page only', async () => {
    const bridge = fakeBridge([], {expired: 0, kept: 0, unrestored: 2});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    // A form's prompt leaves the count for the page.
    expect((await store.takeNotices(['expired', 'dropped', 'changes'])).unrestored).toBe(0);
    expect(bridge.notices.unrestored).toBe(2);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={createFixtureObjectsClient()} onNavigate={vi.fn()} /></DraftsContext.Provider>));
    await until(() => text().includes('2 records you restored on this device did not come back: they were deleted for good, or you can no longer see them.'));
    expect(bridge.notices.unrestored).toBe(0);
  });

  it('shows a change that was handed back, with the way to its record, and tells the member once', async () => {
    const bridge = fakeBridge([returnedRow()], {expired: 0, kept: 0, returned: 1});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const describe = vi.spyOn(client, 'describe');
    const navigate = vi.fn();
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={navigate} /></DraftsContext.Provider>));
    await until(() => text().includes('Changes that were not sent (Visit)'));
    expect(text()).toContain('Changes to 1 record were not sent because you can no longer change those fields. What you typed is kept below.');
    expect(text()).toContain('You can no longer change these fields, so these changes were not sent and the record shows the office’s values.');
    expect(text()).not.toContain('no longer available to you');
    expect(text()).not.toContain('a record you no longer have');
    expect(text()).toContain('OutcomeNeeds parts');
    expect(text()).not.toContain('needs_parts');
    // The draft is never restored or looked up; the record is one tap away.
    expect(describe).not.toHaveBeenCalled();
    await act(async () => { labelled('Open the record')?.click(); });
    expect(navigate).toHaveBeenCalledWith('/o/custom%3Avisit/0000000000000009');
    expect(bridge.notices.returned).toBe(0);
    const discard = named('Discard the changes that were not sent (Visit)');
    await act(async () => { discard?.click(); });
    expect(plain(container.querySelector('[role="alertdialog"]')?.textContent)).toContain('Discard these changes that were not sent (Visit)?');
    expect(bridge.rows).toHaveLength(1);
    const confirm = Array.from(container.querySelectorAll('[role="alertdialog"] button')).find(button => button.textContent === 'Discard') as HTMLButtonElement | undefined;
    await act(async () => { confirm?.click(); });
    await until(() => bridge.rows.length === 0);
  });

  it('offers no way to a record whose id is not one', async () => {
    const row = returnedRow();
    (row.document as DraftDocument).key = {kind: 'kept', object: 'custom:visit', record: '../settings'};
    await renderPage(fakeBridge([row], {expired: 0, kept: 0}));
    await until(() => text().includes('Changes that were not sent (Visit)'));
    expect(labelled('Open the record')).toBeUndefined();
  });

  it('names the record a handed-back lookup points to, on the card and in the copied text', async () => {
    const row = returnedRow();
    (row.document as DraftDocument).kept = {reason: 'not_writable', values: {
      'custom:site': {label: 'Site', type: 'lookup', value: 'sit0000000000042'},
      'custom:depot': {label: 'Depot', type: 'lookup', value: 'dep0000000000007'},
      'custom:about': {label: 'About', type: 'related_to', value: 'job0000000000003'},
    }};
    const bridge = fakeBridge([row, keptRow()], {expired: 0, kept: 0});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const project = await client.describe('custom:project');
    const template = project.fields[0]!;
    const reference = (apiName: string, type: 'lookup' | 'related_to', targets: string[]) => ({...template, apiName, type, referenceObject: type === 'lookup' ? targets[0]! : null, referenceObjects: type === 'related_to' ? targets : null});
    vi.spyOn(client, 'describe').mockImplementation(async () => ({...project, apiName: 'custom:visit', fields: [reference('custom:site', 'lookup', ['custom:site']), reference('custom:depot', 'lookup', ['custom:depot']), reference('custom:about', 'related_to', ['custom:quote', 'custom:job'])]}));
    const apolloRecord = await client.getRecord('custom:project', apollo);
    const getRecord = vi.spyOn(client, 'getRecord').mockImplementation(async (object, id) => {
      // As the member reads: a site and a job they may read, a depot they may not.
      if (object === 'custom:site' && id === 'sit0000000000042') return {...apolloRecord, id, name: 'Harbour depot'};
      if (object === 'custom:job' && id === 'job0000000000003') return {...apolloRecord, id, name: 'Boiler service'};
      throw new Error('not found');
    });
    const written: string[] = [];
    vi.stubGlobal('navigator', {...navigator, clipboard: {writeText: async (value: string) => { written.push(value); }}});
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} /></DraftsContext.Provider>));
    await until(() => text().includes('SiteHarbour depot'));
    expect(text()).toContain('AboutBoiler service');
    // A target the member cannot read stays as it was.
    expect(text()).toContain('DepotA record');
    const card = container.querySelector(`[aria-labelledby="kept-draft-${row.id}"]`);
    const copy = Array.from(card?.querySelectorAll('button') ?? []).find(button => button.textContent?.trim() === 'Copy text');
    await act(async () => { copy?.click(); });
    await until(() => written.length === 1);
    expect(plain(written[0])).toBe('Site: Harbour depot\nDepot: A record\nAbout: Boiler service');
    // A record that left the device keeps no name: nothing of it is read.
    expect(getRecord.mock.calls.every(([object]) => object !== 'custom:visit')).toBe(true);
    expect(getRecord.mock.calls.map(([object, id]) => `${object} ${id}`).sort()).toEqual(['custom:depot dep0000000000007', 'custom:job job0000000000003', 'custom:quote job0000000000003', 'custom:site sit0000000000042']);
    vi.unstubAllGlobals();
  });

  it('keeps a very long value whole, in a box that scrolls and the keyboard reaches', async () => {
    const row = returnedRow();
    const long = 'Gate code changed. '.repeat(6_000);
    (row.document as DraftDocument).kept = {reason: 'not_writable', values: {'custom:report': {label: 'Report', type: 'long_text', value: long}, 'custom:code': {label: 'Code', type: 'text', value: '4471'}}};
    await renderPage(fakeBridge([row], {expired: 0, kept: 0}));
    await until(() => text().includes('Changes that were not sent (Visit)'));
    const box = container.querySelector('dd.kept-draft__long');
    expect(box?.textContent).toBe(long);
    expect(box?.getAttribute('tabindex')).toBe('0');
    expect(container.querySelectorAll('dd.kept-draft__long')).toHaveLength(1);
    // The buttons still follow it.
    expect(labelled('Open the record')).toBeDefined();
  });

  it('announces nothing for a handed-back draft that holds no value', async () => {
    const row = returnedRow();
    (row.document as DraftDocument).kept = {reason: 'not_writable', values: {}};
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', fakeBridge([row]).fetcher);
    expect(returnedDraftFor(await store.list(), 'custom:visit', '0000000000000009')).toBeUndefined();
  });

  it('words the record\'s warning for one field or several, in both languages', async () => {
    const row = returnedRow();
    (row.document as DraftDocument).kept = {reason: 'not_writable', values: {'custom:outcome': {label: 'Outcome', type: 'text', value: 'Done'}, 'custom:code': {label: 'Code', type: 'text', value: '4471'}}};
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', fakeBridge([row]).fetcher);
    const draft = returnedDraftFor(await store.list(), 'custom:visit', '0000000000000009');
    await act(async () => root.render(<ReturnedEditsNotice draft={draft} onNavigate={() => undefined} />));
    expect(text()).toContain('Changes you made here were not sent');
    expect(text()).toContain('You can no longer change those fields, so this record shows the office’s values. What you typed is kept in Drafts.');
    // Never a form's submit button.
    expect(labelled('See what was not sent')?.getAttribute('type')).toBe('button');
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT']}><ReturnedEditsNotice draft={draft} onNavigate={() => undefined} /></LanguageProvider>));
    await until(() => text().includes('Alterações que fez aqui não foram enviadas'));
    expect(text()).toContain('Já não pode alterar esses campos, por isso este registo mostra os valores do escritório. O que escreveu está guardado em Rascunhos.');
  });

  it('shows the warning on a record page already open when a sync hands a change back, and reads the record again', async () => {
    const bridge = fakeBridge([], {expired: 0, kept: 0});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const getRecord = vi.spyOn(client, 'getRecord');
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><ObjectRecordPage client={client} apiName="custom:project" recordId={apollo} onNavigate={() => undefined} /></DraftsContext.Provider>));
    await until(() => container.querySelector('h1')?.textContent !== undefined && getRecord.mock.calls.length > 0 && !text().includes('Loading'));
    expect(text()).not.toContain('A change you made here was not sent');
    const reads = getRecord.mock.calls.length;
    // A sync hands the change back while the page stays open.
    const row = returnedRow();
    (row.document as DraftDocument).key = {kind: 'kept', object: 'custom:project', record: apollo};
    (row.document as DraftDocument).object = 'custom:project';
    bridge.rows.push({...row, object: 'custom:project', key: `["kept","custom:project","${apollo}","not_writable"]`});
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
    await until(() => text().includes('A change you made here was not sent'));
    await until(() => getRecord.mock.calls.length > reads);
  });

  it('reads the record again when the form that was open over a hand-back closes', async () => {
    const bridge = fakeBridge([], {expired: 0, kept: 0});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const getRecord = vi.spyOn(client, 'getRecord');
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><ObjectRecordPage client={client} apiName="custom:project" recordId={apollo} onNavigate={() => undefined} /></DraftsContext.Provider>));
    await until(() => container.querySelector('h1')?.textContent !== undefined && getRecord.mock.calls.length > 0 && !text().includes('Loading'));
    const button = (label: string) => [...container.querySelectorAll('button')].find(item => plain(item.textContent) === label);
    await act(async () => { button('Edit')?.click(); });
    await until(() => container.querySelector('[role="dialog"]') !== null);
    // The hand-back lands while the form is open: the record is left alone under it.
    const row = returnedRow();
    (row.document as DraftDocument).key = {kind: 'kept', object: 'custom:project', record: apollo};
    (row.document as DraftDocument).object = 'custom:project';
    bridge.rows.push({...row, object: 'custom:project', key: `["kept","custom:project","${apollo}","not_writable"]`});
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
    await until(() => text().includes('A change you made here was not sent'));
    const reads = getRecord.mock.calls.length;
    // Closing the form reads it, so the page stops showing the value that was not sent.
    await act(async () => { button('Cancel')?.click(); });
    await until(() => container.querySelector('[role="dialog"]') === null);
    await until(() => getRecord.mock.calls.length > reads);
  });

  it('tells the member on the record itself, in their language, with the way to what they typed', async () => {
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', fakeBridge([returnedRow(), keptRow(), editRow('AP-9')]).fetcher);
    const drafts = await store.list();
    expect(returnedDraftFor(drafts, 'custom:visit', '0000000000000009')?.meta.id).toBe(returnedRow().id);
    // Not the draft of a record that left, nor another record's.
    expect(returnedDraftFor(drafts, 'custom:visit', '0000000000000008')).toBeUndefined();
    expect(returnedDraftFor(drafts.filter(draft => draft.meta.id !== returnedRow().id), 'custom:visit', '0000000000000009')).toBeUndefined();
    const navigate = vi.fn();
    await act(async () => root.render(<ReturnedEditsNotice draft={returnedDraftFor(drafts, 'custom:visit', '0000000000000009')} onNavigate={navigate} />));
    expect(text()).toContain('A change you made here was not sent');
    expect(text()).toContain('this record shows the office’s value. What you typed is kept in Drafts.');
    await act(async () => { labelled('See what was not sent')?.click(); });
    expect(navigate).toHaveBeenCalledWith(`/drafts?draft=${returnedRow().id}`);
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT']}><ReturnedEditsNotice draft={returnedDraftFor(drafts, 'custom:visit', '0000000000000009')} onNavigate={navigate} /></LanguageProvider>));
    await until(() => text().includes('Uma alteração que fez aqui não foi enviada'));
    expect(labelled('Ver o que não foi enviado')).toBeDefined();
    await act(async () => root.render(<ReturnedEditsNotice draft={undefined} onNavigate={navigate} />));
    expect(text()).toBe('');
  });

  it('focuses the kept draft a link names, as the conflict review\'s does', async () => {
    const row = keptRow();
    const bridge = fakeBridge([row, editRow('AP-9')], {expired: 0, kept: 0});
    await renderPage(bridge, row.id);
    await until(() => document.activeElement?.id === `kept-draft-${row.id}`);
    expect(plain(document.activeElement?.textContent)).toBe('Unsent changes to a record you no longer have (Visit)');
  });

  it('focuses the draft a second link names while the page stays open', async () => {
    const first = keptRow();
    const second = keptRow('018f0000-0000-7000-8000-00000000c002');
    const bridge = fakeBridge([first, second], {expired: 0, kept: 0});
    const {runtime, client} = await renderPage(bridge, first.id);
    await until(() => document.activeElement?.id === `kept-draft-${first.id}`);
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} focusDraft={second.id} /></DraftsContext.Provider>));
    await until(() => document.activeElement?.id === `kept-draft-${second.id}`);
  });

  it('says so when the draft a link names is no longer there', async () => {
    const bridge = fakeBridge([keptRow()], {expired: 0, kept: 0});
    await renderPage(bridge, '018f0000-0000-7000-8000-0000000000ff');
    await until(() => text().includes('The draft you opened is no longer here: it was discarded or has expired.'));
  });

  const missingNotice = 'The draft you opened is no longer here: it was discarded or has expired.';
  const rerender = async (runtime: DraftRuntime, client: ObjectsClient, focusDraft?: string) => {
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} focusDraft={focusDraft} /></DraftsContext.Provider>));
  };

  it('ignores a link whose draft is not a draft id', async () => {
    const row = keptRow();
    const bridge = fakeBridge([row], {expired: 0, kept: 0});
    await renderPage(bridge, row.id.toUpperCase());
    await until(() => text().includes('Unsent changes to a record you no longer have (Visit)'));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
    expect(text()).not.toContain(missingNotice);
    expect(document.activeElement?.id ?? '').not.toContain(row.id);
  });

  it('focuses a form draft a link names in its row', async () => {
    const row = editRow('AP-9');
    const bridge = fakeBridge([keptRow(), row], {expired: 0, kept: 0});
    await renderPage(bridge, row.id);
    await until(() => document.activeElement?.id === `form-draft-${row.id}`);
    expect(document.activeElement?.tagName).toBe('TH');
    expect(text()).not.toContain(missingNotice);
  });

  it('clears the notice when the link goes, and focuses the same draft linked again', async () => {
    const row = keptRow();
    const bridge = fakeBridge([row], {expired: 0, kept: 0});
    const {runtime, client} = await renderPage(bridge, '018f0000-0000-7000-8000-0000000000ff');
    await until(() => text().includes(missingNotice));
    await rerender(runtime, client, row.id);
    await until(() => document.activeElement?.id === `kept-draft-${row.id}`);
    expect(text()).not.toContain(missingNotice);
    await rerender(runtime, client, '018f0000-0000-7000-8000-0000000000ff');
    await until(() => text().includes(missingNotice));
    await rerender(runtime, client, undefined);
    await until(() => !text().includes(missingNotice));
    (document.activeElement as HTMLElement | null)?.blur();
    await rerender(runtime, client, row.id);
    await until(() => document.activeElement?.id === `kept-draft-${row.id}`);
  });

  it('keeps a draft the device refused to discard, and says so', async () => {
    const bridge = fakeBridge([keptRow(), editRow('AP-9')], {expired: 0, kept: 0}, {refuseDelete: true});
    await renderPage(bridge);
    await until(() => text().includes('Gate code') && named('Discard Apollo') !== undefined);
    await act(async () => { named('Discard Apollo')?.click(); });
    await until(() => text().includes('The draft could not be discarded.'));
    expect(named('Discard Apollo')).toBeDefined();
    await act(async () => { named('Discard your unsent changes (Visit)')?.click(); });
    const confirm = Array.from(container.querySelectorAll('[role="alertdialog"] button')).find(button => button.textContent === 'Discard') as HTMLButtonElement | undefined;
    await act(async () => { confirm?.click(); });
    await until(() => container.querySelector('.kept-draft [role="alert"], .kept-draft .ui-alert') !== null || text().split('The draft could not be discarded.').length > 2);
    expect(text()).toContain('Gate code');
    expect(bridge.rows).toHaveLength(2);
  });

  it('says once that changes went with fields no longer available, with no count, field or value', async () => {
    const bridge = fakeBridge([], {expired: 0, kept: 0, dropped: 4});
    await renderPage(bridge);
    await until(() => text().includes('Some changes were dropped because those fields no longer exist or are not available to you.'));
    expect(text()).not.toContain('could not be restored');
    expect(text()).not.toContain('4');
    expect(bridge.notices).toEqual({expired: 0, kept: 0, dropped: 0});
  });

  it('says it in Portuguese', async () => {
    const bridge = fakeBridge([], {expired: 0, kept: 0, dropped: 1});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const messages = await loadMessages('pt-PT');
    await act(async () => root.render(<LanguageProvider preferred={['pt-PT']} initial={{language: 'pt-PT', messages}}><DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} /></DraftsContext.Provider></LanguageProvider>));
    await until(() => text().includes('Algumas alterações foram descartadas porque esses campos já não existem ou não estão disponíveis para si.'));
  });

  it('names each row\'s controls with the draft\'s title, as people say and tests find them', async () => {
    const bridge = fakeBridge([editRow('AP-9')]);
    await renderPage(bridge);
    await until(() => named('Open Apollo') !== undefined);
    const row = named('Open Apollo')?.closest('tr');
    expect(row?.querySelector('th[scope="row"]')?.textContent).toBe('Apollo');
    // No bidirectional isolates inside an accessible name.
    for (const button of buttons()) expect(button.getAttribute('aria-label') ?? '').not.toMatch(/[\u2066-\u2069]/);
    expect(named('Discard Apollo')).toBeDefined();
    // An action draft with no label reads "Action", not "Action: ".
    expect(text()).not.toContain('Action:');
  });

  it('still announces kept drafts after a form has shown its own prompt', async () => {
    const bridge = fakeBridge([editRow('AP-9'), keptRow()], {expired: 1, kept: 1});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution, member, workspace};
    const client = createFixtureObjectsClient();
    const object = await client.describe('custom:project');
    const record = await client.getRecord('custom:project', apollo);
    await act(async () => {
      root.render(<DraftsContext.Provider value={runtime}><RecordForm client={client} object={object} record={record} draft={{key: editKey}} onCancel={() => undefined} onSaved={() => undefined} /></DraftsContext.Provider>);
    });
    await until(() => text().includes('You have an unsaved draft'));
    expect(text()).toContain('1 draft expired');
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} /></DraftsContext.Provider>));
    await until(() => text().includes('1 record is no longer available to you.'));
    expect(bridge.notices).toEqual({expired: 0, kept: 0});
  });
});
