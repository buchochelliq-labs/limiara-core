// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {DraftsPage, keptText} from './DraftsPage';
import {HostDraftStore} from './hostStore';
import {createDraftRuntime, DraftsContext, type DraftRuntime} from './runtime';
import type {DraftDocument, DraftKey} from './types';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const member = '018f0000-0000-7000-8000-000000000101';
const workspace = '018f0000-0000-7000-8000-000000000001';
const editKey: DraftKey = {kind: 'edit', object: 'custom:project', record: '0000000000000001'};

type Row = {id: string; key: string; kind: string; object: string; changed_at: number; revision: number; writer: string; size: number; document: unknown};

/** The bridge's draft routes, as `crates/platform-device/src/drafts.rs` answers them, for one member. */
function fakeBridge(rows: Row[] = [], notices = {expired: 0, kept: 0}) {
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
    if (rest === '/notices') { const taken = {...notices, dropped: 0}; notices.expired = 0; notices.kept = 0; return answer(200, taken); }
    const id = decodeURIComponent(rest.slice(1));
    const found = rows.find(row => row.id === id);
    if (method === 'GET') return found ? answer(200, found) : answer(404, {code: 'drafts.not_found'});
    if (method === 'DELETE') { rows.splice(rows.findIndex(row => row.id === id) >>> 0, found ? 1 : 0); return answer(204); }
    const body = JSON.parse(String(init?.body)) as {key: string; kind: string; object: string; document: unknown; expected_revision: number; writer: string};
    if (found && found.revision !== body.expected_revision) return answer(409, {code: 'drafts.revision_conflict'});
    if (!found && rows.length >= 50) return answer(422, {code: 'drafts.limit'});
    const row: Row = {id, key: body.key, kind: body.kind, object: body.object, changed_at: Date.now(), revision: (found?.revision ?? 0) + 1, writer: body.writer, size: JSON.stringify(body.document).length, document: body.document};
    if (found) Object.assign(found, row); else rows.push(row);
    return answer(200, row);
  }) as unknown as typeof fetch;
  return {fetcher, calls, rows};
}

function editDraft(code: string): DraftDocument {
  return {format: 1, key: editKey, object: 'custom:project', objectLabel: 'Project', record: {id: '0000000000000001', version: 1, name: 'Apollo'}, fields: {'custom:code': {start: 'AP-1', value: code, type: 'text'}}, startedAt: Date.now(), changedAt: Date.now()};
}

const keptRow = (): Row => ({
  id: '018f0000-0000-7000-8000-00000000c001',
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
    kept: {reason: 'access_lost', values: {notes: {label: null, type: 'long_text', value: '<b>Gate code 4411</b>; client wants a call first'}, 'custom:arrived': {label: 'Arrived', type: 'checkbox', value: true}}},
    startedAt: Date.now(),
    changedAt: Date.now(),
  },
});

describe('the device draft store', () => {
  it('writes, reads and discards drafts through the bridge, with the browser store\'s refusals', async () => {
    const bridge = fakeBridge();
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const id = '018f0000-0000-7000-8000-00000000d001';
    const saved = await store.put(id, editDraft('AP-2'), 0);
    expect(saved.ok).toBe(true);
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

  it('drops a document it cannot read and counts it', async () => {
    const bridge = fakeBridge([{...keptRow(), id: 'bad', document: {format: 9}}]);
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    expect(await store.list()).toEqual([]);
    expect(bridge.rows).toEqual([]);
    expect((await store.takeNotices()).dropped).toBe(1);
  });

  it('is what a host contribution builds, without a browser key', async () => {
    const bridge = fakeBridge();
    const runtime = await createDraftRuntime({contribution: {store: 'host', expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576}, member, workspace, drafts: null, fetcher: bridge.fetcher});
    expect(runtime?.status).toBe('ready');
    expect(bridge.calls.some(call => call.includes('draft-key'))).toBe(false);
  });
});

describe('a kept draft on the Drafts page', () => {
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

  async function until(check: () => boolean) {
    for (let attempt = 0; attempt < 200 && !check(); attempt += 1) {
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 10)); });
    }
    expect(check()).toBe(true);
  }

  it('shows only what the member typed, as text, and can be discarded', async () => {
    const bridge = fakeBridge([keptRow()], {expired: 0, kept: 1});
    const store = new HostDraftStore(workspace, member, {expiryDays: 7}, 'tab-a', bridge.fetcher);
    const runtime: DraftRuntime = {status: 'ready', store, contribution: {store: 'host', expiryDays: 7, maxDrafts: 50, maxBytes: 1_048_576}, member, workspace};
    const client = createFixtureObjectsClient();
    const describe = vi.spyOn(client, 'describe');
    await act(async () => root.render(<DraftsContext.Provider value={runtime}><DraftsPage client={client} onNavigate={() => undefined} /></DraftsContext.Provider>));
    // Quoted values are isolated with marks for right-to-left text; read past them.
    const plain = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
    await until(() => plain().includes('Unsent changes to a record you no longer have (Visit)'));
    const text = plain();
    expect(text).toContain('1 record is no longer yours.');
    expect(text).toContain('kept on this device');
    expect(text).toContain('Notes');
    expect(text).toContain('ArrivedYes');
    // Values are inert text, never markup.
    expect(container.querySelector('dd b')).toBeNull();
    expect(text).toContain('<b>Gate code 4411</b>; client wants a call first');
    // The record is gone: it is never looked up, and there is nothing to open.
    expect(describe).not.toHaveBeenCalled();
    expect(Array.from(container.querySelectorAll('button')).some(button => button.textContent === 'Open')).toBe(false);
    const discard = Array.from(container.querySelectorAll('.kept-draft button')).find(button => button.getAttribute('aria-label')?.replace(/[\u2066-\u2069]/g, '') === 'Discard your unsent changes (Visit)') as HTMLButtonElement | undefined;
    expect(discard).toBeTruthy();
    await act(async () => { discard?.click(); });
    await until(() => bridge.rows.length === 0);
    await until(() => !(container.textContent ?? '').includes('Gate code'));
  });

  it('writes kept values as plain text', () => {
    expect(keptText('a')).toBe('a');
    expect(keptText(true)).toBe('true');
    expect(keptText(false, {yes: 'Sim', no: 'Não'})).toBe('Não');
    expect(keptText(['x', 'y'])).toBe('x, y');
    expect(keptText({street: 'Rua Augusta 12', city: 'Lisboa'})).toBe('Rua Augusta 12, Lisboa');
    expect(keptText(null)).toBe('');
  });
});
