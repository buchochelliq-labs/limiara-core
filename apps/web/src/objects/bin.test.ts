import {describe, expect, it, vi} from 'vitest';
import {createObjectsApiClient, ObjectsApiError} from './api';
import {binPageFromApi, isInBin, readBin, restoreAll, restoreSteps, type BinMaster, type BinRow} from './bin';
import {movedBinRoute, recycleBinRoute} from './binRoute';

const row = (id: string, minutesAgo: number, more: Partial<BinRow> = {}): BinRow => ({id, object: 'custom:thing', label: 'Thing', name: id.toUpperCase(), version: 2, deletedAt: new Date(Date.UTC(2026, 11, 20, 12) - minutesAgo * 60_000).toISOString(), deletedBy: null, keptUntil: null, keptReason: null, canRestore: true, linked: 0, belongsTo: null, ...more});
const master = (id: string): BinMaster => ({id, object: 'custom:plan', label: 'Plan', name: id.toUpperCase(), version: 5});
const ids = (steps: {id: string}[]) => steps.map(step => step.id);

/**
 * An engine that keeps links as the real one does: deleting a record clears
 * the links to it, and restoring it puts each back only where the record
 * that held it is out of the bin, then forgets them.
 */
function engine(links: Record<string, string>) {
  const deleted = new Map<string, string[]>();
  return {
    links,
    remove(id: string) {
      const cleared = Object.keys(links).filter(from => links[from] === id && !deleted.has(from));
      cleared.forEach(from => delete links[from]);
      deleted.set(id, cleared);
    },
    async undeleteRecord(_object: string, id: string) {
      const cleared = deleted.get(id) ?? [];
      deleted.delete(id);
      const back = cleared.filter(from => !deleted.has(from));
      back.forEach(from => { links[from] = id; });
      return {lookupsRestored: {restored: back.length, skipped: cleared.length - back.length}};
    },
  };
}

describe('the order several are restored in (ADR 0056 §4)', () => {
  it('puts X’s link to Y back, whichever of them was chosen first', async () => {
    // Y was deleted first, which cleared X's link to it, then X.
    const y = row('y', 10);
    const x = row('x', 5);
    for (const chosen of [[x, y], [y, x]]) {
      const store = engine({x: 'y'});
      store.remove('y');
      store.remove('x');
      expect(store.links).toEqual({});
      const result = await restoreAll(store, restoreSteps(chosen));
      expect(ids(result.restored)).toEqual(['x', 'y']);
      expect(store.links).toEqual({x: 'y'});
      expect(result.links).toEqual({restored: 1, skipped: 0});
    }
    // The other way round the link is lost, which is why the order matters.
    const store = engine({x: 'y'});
    store.remove('y');
    store.remove('x');
    await store.undeleteRecord('', 'y');
    await store.undeleteRecord('', 'x');
    expect(store.links).toEqual({});
  });

  it('puts a record’s own master before it, however they were chosen or deleted', () => {
    const plan = row('plan', 5, {object: 'custom:plan'});
    // A phone's clock can put the master's deletion before its detail's.
    for (const late of [row('visit', 10, {canRestore: false, belongsTo: master('plan')}), row('visit', 1, {canRestore: false, belongsTo: master('plan')})]) {
      expect(ids(restoreSteps([late, plan]))).toEqual(['plan', 'visit']);
      expect(ids(restoreSteps([plan, late]))).toEqual(['plan', 'visit']);
    }
  });

  it('brings a master nobody chose, once, in its own place when it is shown and first when it is not', () => {
    const one = row('one', 10, {canRestore: false, belongsTo: master('plan')});
    const two = row('two', 12, {canRestore: false, belongsTo: master('plan')});
    const other = row('other', 1);
    const plan = row('plan', 5, {object: 'custom:plan', version: 5});
    expect(ids(restoreSteps([two, other, one], [other, plan, one, two]))).toEqual(['other', 'plan', 'one', 'two']);
    const steps = restoreSteps([two, other, one]);
    expect(ids(steps)).toEqual(['plan', 'other', 'one', 'two']);
    expect(steps[0]).toEqual({id: 'plan', object: 'custom:plan', name: 'PLAN', version: 5, rows: ['two', 'one']});
  });

  it('leaves out what the member may not restore', () => {
    expect(restoreSteps([row('a', 1, {canRestore: false}), row('b', 2, {canRestore: false, belongsTo: 'unnamed'})])).toEqual([]);
  });

  it('stops at a member signed out, and when told to, saying what was not tried', async () => {
    const three = restoreSteps([row('a', 1), row('b', 2), row('c', 3)]);
    const out = {undeleteRecord: vi.fn(async (_object: string, id: string) => { if (id === 'b') throw new ObjectsApiError('unavailable', 'auth.unauthenticated'); return {lookupsRestored: null}; })};
    const ended = await restoreAll(out, three);
    expect(out.undeleteRecord).toHaveBeenCalledTimes(2);
    expect({restored: ids(ended.restored), left: ids(ended.left), failures: ended.failures, ended: ended.ended}).toEqual({restored: ['a'], left: ['b', 'c'], failures: [], ended: 'signed_out'});
    const done: number[] = [];
    const stopped = await restoreAll({undeleteRecord: async () => ({lookupsRestored: null})}, three, {stopped: () => done.length === 2, at: step => done.push(step)});
    expect(done).toEqual([1, 2]);
    expect({left: ids(stopped.left), ended: stopped.ended}).toEqual({left: ['c'], ended: 'stopped'});
  });

  it('stops once another member is signed in', async () => {
    const undeleteRecord = vi.fn(async () => ({lookupsRestored: null}));
    const ended = await restoreAll({undeleteRecord}, restoreSteps([row('a', 1), row('b', 2)]), {same: async () => undeleteRecord.mock.calls.length < 1});
    expect(undeleteRecord).toHaveBeenCalledTimes(1);
    expect({left: ids(ended.left), ended: ended.ended}).toEqual({left: ['b'], ended: 'another'});
  });

  it('goes on after a failure', async () => {
    const client = {undeleteRecord: vi.fn(async (_object: string, id: string) => {
      if (id === 'b') throw new ObjectsApiError('conflict', 'records.duplicate_value');
      return {lookupsRestored: id === 'a' ? null : {restored: 0, skipped: 2}};
    })};
    const result = await restoreAll(client, restoreSteps([row('a', 1), row('b', 2), row('c', 3)]));
    expect(ids(result.restored)).toEqual(['a', 'c']);
    expect(result.failures.map(({step}) => step.id)).toEqual(['b']);
    expect(result.links).toEqual({restored: 0, skipped: 2});
  });

  it('stops at a restore that may still work, so that no link is lost', async () => {
    // x links to y. The restore of x answers too late, and is done after everything else.
    const chosen = [row('x', 1), row('y', 2), row('z', 3)];
    for (const reason of [new Error('no answer in time'), new ObjectsApiError('unavailable'), new ObjectsApiError('unavailable', 'platform.unavailable')]) {
      const store = engine({x: 'y'});
      store.remove('y');
      store.remove('x');
      let late = async () => {};
      const client = {undeleteRecord: vi.fn(async (object: string, id: string) => {
        if (id !== 'x') return store.undeleteRecord(object, id);
        late = async () => { await store.undeleteRecord(object, id); };
        throw reason;
      })};
      const result = await restoreAll(client, restoreSteps(chosen));
      expect(client.undeleteRecord).toHaveBeenCalledTimes(1);
      expect({restored: ids(result.restored), left: ids(result.left), ended: result.ended}).toEqual({restored: [], left: ['y', 'z'], ended: 'stopped'});
      expect(result.failures.map(({step}) => step.id)).toEqual(['x']);
      await late();
      await restoreAll(client, result.left);
      expect(store.links).toEqual({x: 'y'});
    }
  });

  it('has nothing left to stop when the last restore goes unanswered, and goes on after a refusal', async () => {
    const steps = restoreSteps([row('a', 1), row('b', 2)]);
    const failing = (wrong: string, reason: unknown) => ({undeleteRecord: async (_object: string, id: string) => { if (id === wrong) throw reason; return {lookupsRestored: null}; }});
    expect(await restoreAll(failing('b', new Error('no answer')), steps)).toMatchObject({left: [], ended: null});
    expect(ids((await restoreAll(failing('a', new ObjectsApiError('denied')), steps)).restored)).toEqual(['b']);
  });
});

describe('reading the bin', () => {
  it('carries on with a search that answered little, until it has a page or the bin ends', async () => {
    const pages = [{rows: [], nextCursor: '1'}, {rows: [row('a', 1)], nextCursor: '2'}, {rows: [row('a', 1), row('b', 2)], nextCursor: null}];
    const listBin = vi.fn(async (query: {cursor?: string}) => pages[Number(query.cursor ?? 0)]!);
    const found: number[] = [];
    const read = await readBin({listBin}, {search: 'boiler'}, 50, undefined, (rows, cursor) => { found.push(rows.length); expect(cursor).not.toBeNull(); });
    expect(ids(read.rows)).toEqual(['a', 'b']);
    expect(read.nextCursor).toBeNull();
    expect(found).toEqual([0, 1]);
    expect(await readBin({listBin}, {search: 'boiler'}, 1)).toMatchObject({nextCursor: '2'});
  });

  it('stops after a bounded number of requests that find little, keeping where to carry on', async () => {
    let asked = 0;
    const listBin = vi.fn(async () => ({rows: [], nextCursor: `c${asked += 1}`}));
    expect(await readBin({listBin}, {search: 'rare', limit: 50}, 50)).toEqual({rows: [], nextCursor: 'c21'});
    expect(listBin).toHaveBeenCalledTimes(21);
  });

  it('looks one record up by name, and claims nothing it did not see', async () => {
    const step = {id: 'a', object: 'custom:thing', name: ` ${'n'.repeat(120)}`};
    const answers = (rows: BinRow[], nextCursor: string | null) => ({listBin: vi.fn(async () => ({rows, nextCursor}))});
    const found = answers([row('a', 1)], 'more');
    expect(await isInBin(found, step)).toBe(true);
    expect(found.listBin).toHaveBeenCalledWith({type: 'custom:thing', search: 'n'.repeat(100), limit: 200}, undefined);
    expect(await isInBin(answers([row('b', 1)], null), step)).toBe(false);
    // Whole characters, as the server counts them: half of one matches nothing.
    const emoji = answers([], null);
    await isInBin(emoji, {...step, name: `${'n'.repeat(99)}\u{1F600} tail`});
    expect(emoji.listBin).toHaveBeenCalledWith(expect.objectContaining({search: `${'n'.repeat(99)}\u{1F600}`}), undefined);
    expect(await isInBin(answers([row('b', 1)], 'more'), step)).toBeNull();
    expect(await isInBin({listBin: async () => { throw new ObjectsApiError('unavailable'); }}, step)).toBeNull();
  });

  it('asks the workspace’s routes, with only the parameters it has', async () => {
    const answer = {data: [{id: '0a4', object: 'custom:visit', label: 'Visit', name: 'January', version: 3, deleted_at: '2026-12-20T09:00:00Z', deleted_by: {id: 'u1', name: 'Ana'}, kept_until: '2027-01-04T09:00:00Z', kept_reason: null, can_restore: false, linked: 2, belongs_to: {can_restore: true, id: '0a2', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 5}}], next_cursor: 'c2'};
    const fetcher = vi.fn(async (url: string) => new Response(JSON.stringify(String(url).endsWith('/types') ? {data: [{object: 'custom:visit', label: 'Visit', plural_label: 'Visits'}]} : answer)));
    const client = createObjectsApiClient('w 1', fetcher as unknown as typeof fetch);
    const page = await client.listBin({type: 'custom:visit', search: 'a&b', mine: true, sort: 'name', limit: 50, cursor: 'c1'});
    expect(page).toEqual({nextCursor: 'c2', rows: [{id: '0a4', object: 'custom:visit', label: 'Visit', name: 'January', version: 3, deletedAt: '2026-12-20T09:00:00Z', deletedBy: {id: 'u1', name: 'Ana'}, keptUntil: '2027-01-04T09:00:00Z', keptReason: null, canRestore: false, linked: 2, belongsTo: {id: '0a2', object: 'custom:plan', label: 'Plan', name: 'Boiler cover', version: 5}}]});
    await client.listBin({});
    expect(await client.binTypes()).toEqual([{object: 'custom:visit', label: 'Visit', pluralLabel: 'Visits'}]);
    expect(fetcher.mock.calls.map(call => call[0])).toEqual([
      '/api/v1/workspaces/w%201/recycle-bin/records?type=custom%3Avisit&search=a%26b&deleted_by=me&sort=name&limit=50&cursor=c1',
      '/api/v1/workspaces/w%201/recycle-bin/records',
      '/api/v1/workspaces/w%201/recycle-bin/types',
    ]);
  });

  it('refuses an answer it cannot read, and names nothing it was not told', () => {
    for (const wrong of [null, {}, {data: 'none'}, {data: [{id: 'a'}]}]) expect(() => binPageFromApi(wrong)).toThrow(ObjectsApiError);
    const [read] = binPageFromApi({data: [{id: 'a', object: 'o', name: 'A', version: 1, deleted_at: '2026-12-20T09:00:00Z', can_restore: true, belongs_to: {can_restore: false}}]}).rows;
    expect(read).toMatchObject({belongsTo: 'unnamed', canRestore: false, deletedBy: null, keptUntil: null, keptReason: null, linked: 0});
  });
});

describe('the addresses', () => {
  it('leads each object’s old bin to the page with its type chosen', () => {
    expect(recycleBinRoute()).toBe('/recycle-bin');
    expect(movedBinRoute('/o/custom%3Aboat', '?view=recycle-bin')).toBe('/recycle-bin?type=custom%3Aboat');
    expect(movedBinRoute('/o/custom:boat', '?view=recycle-bin')).toBe('/recycle-bin?type=custom%3Aboat');
    for (const [route, search] of [['/o/custom:boat', '?view=board'], ['/o/custom:boat/1', '?view=recycle-bin'], ['/recycle-bin', '']] as const) expect(movedBinRoute(route, search)).toBeUndefined();
  });
});
