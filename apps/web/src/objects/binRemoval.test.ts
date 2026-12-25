import {describe, expect, it, vi} from 'vitest';
import {createObjectsApiClient, ObjectsApiError} from './api';
import type {BinRow} from './bin';
import {afterSilence, binToEmptyFromApi, deleteAll, emptyAll, previewRemoval, type BinBatch, type BinFate} from './binRemoval';
import {createStay} from './stay';

const row = (id: string, more: Partial<BinRow> = {}): BinRow => ({id, object: 'custom:job', label: 'Job', name: id, version: 3, deletedAt: '2026-12-20T09:00:00Z', deletedBy: null, keptUntil: null, keptReason: null, canRestore: true, linked: 0, belongsTo: null, ...more});
const many = (count: number) => Array.from({length: count}, (_, index) => row(`r${index}`));
const gone = (id: string, linked = 0): BinFate => ({id, linked, code: null});
const stays = (id: string, code: string): BinFate => ({id, linked: 0, code});
type Sent = readonly {id: string; linked: number}[];
const asked = (rows: BinRow[], linked = 0) => rows.map(item => ({row: item, linked}));

describe('the question before deleting for good (ADR 0056 §5)', () => {
  it('asks for at most a hundred at a time, all before it answers', async () => {
    const previewBinDeletion = vi.fn(async (records: readonly {id: string}[]) => ({fates: records.map(({id}) => id === 'r7' ? stays(id, 'recycle_bin.feature_off') : gone(id, id === 'r1' ? 2 : 0)), linked: 2}));
    const removal = await previewRemoval({previewBinDeletion}, many(250));
    expect(previewBinDeletion.mock.calls.map(([records]) => records.length)).toEqual([100, 100, 50]);
    expect(previewBinDeletion.mock.calls[0]?.[0][0]).toEqual({object: 'custom:job', id: 'r0', version: 3});
    expect(removal.going).toHaveLength(249);
    expect(removal.kept).toEqual([{row: expect.objectContaining({id: 'r7'}), code: 'recycle_bin.feature_off'}]);
    // One tied to records of two requests was counted twice.
    expect([removal.linked, removal.atMost]).toEqual([6, true]);
    expect((await previewRemoval({previewBinDeletion}, many(3))).atMost).toBe(false);
  });

  it('has no answer when one part has none', async () => {
    const previewBinDeletion = vi.fn(async (records: readonly {id: string}[]) => { if (records[0]?.id === 'r100') throw new ObjectsApiError('unavailable'); return {fates: records.map(({id}) => gone(id)), linked: 0}; });
    await expect(previewRemoval({previewBinDeletion}, many(150))).rejects.toThrow();
  });
});

describe('deleting for good', () => {
  const answering = (answer: (records: Sent) => BinFate[]) => vi.fn(async (records: Sent) => { const fates = answer(records); return {fates, deleted: fates.reduce((sum, fate) => sum + (fate.code === null ? 1 + fate.linked : 0), 0)}; });

  it('sends each record with the version and the number it was shown with, a hundred at a time', async () => {
    const deleteFromBin = answering(records => records.map(({id, linked}) => gone(id, linked)));
    const at = vi.fn();
    const result = await deleteAll({deleteFromBin}, asked(many(201), 1), {at});
    expect(deleteFromBin.mock.calls.map(([records]) => records.length)).toEqual([100, 100, 1]);
    expect(deleteFromBin.mock.calls[2]?.[0]).toEqual([{object: 'custom:job', id: 'r200', version: 3, linked: 1}]);
    expect([result.deleted, result.gone.length, result.ended, at.mock.calls]).toEqual([402, 201, null, [[200], [400], [402]]]);
  });

  it('goes on after records that stay, each with its reason', async () => {
    const deleteFromBin = answering(records => records.map(({id}) => id === 'r1' ? stays(id, 'recycle_bin.linked_changed') : gone(id)));
    const result = await deleteAll({deleteFromBin}, asked(many(101)));
    expect(deleteFromBin).toHaveBeenCalledTimes(2);
    expect(result.kept.map(({row: {id}, code}) => [id, code])).toEqual([['r1', 'recycle_bin.linked_changed']]);
    expect(result.deleted).toBe(100);
  });

  it('counts one that went with its master in an earlier request among those that went', async () => {
    const rows = [...many(100), row('detail'), row('other')];
    const deleteFromBin = answering(records => records.map(({id}) => ['detail', 'other', 'r50'].includes(id) ? stays(id, 'resource.unavailable') : gone(id, id === 'r0' ? 1 : 0)));
    const result = await deleteAll({deleteFromBin}, asked(rows));
    expect([result.deleted, result.gone.length]).toEqual([100, 100]);
    // One of the same request as its master is answered with it, so this one was gone before.
    // Only one linked record went, so only one of the two that are missing later went with it.
    expect(result.kept.map(({row: {id}}) => id)).toEqual(['r50', 'other']);
  });

  it('stops before the next request when told to, when another member is signed in, and once the workspace is left', async () => {
    const deleteFromBin = answering(records => records.map(({id}) => gone(id)));
    let done = 0;
    expect(await deleteAll({deleteFromBin}, asked(many(150)), {at: () => { done += 1; }, stopped: () => done === 1})).toMatchObject({deleted: 100, ended: 'stopped', left: {length: 50}});
    expect(await deleteAll({deleteFromBin}, asked(many(150)), {same: async () => false})).toMatchObject({deleted: 0, ended: 'another', left: {length: 150}});
    const stay = createStay();
    const run = stay.remove({deleteFromBin}, {going: asked(many(150)), kept: [], linked: 0, atMost: false});
    stay.end();
    expect(await run.done).toMatchObject({kind: 'delete', result: {deleted: 0, ended: 'stopped'}});
  });

  it('stops when told to while it finds out who is signed in, and when nobody can say who is', async () => {
    const deleteFromBin = answering(records => records.map(({id}) => gone(id)));
    let stopping = false;
    expect(await deleteAll({deleteFromBin}, asked(many(2)), {same: async () => { stopping = true; return true; }, stopped: () => stopping})).toMatchObject({deleted: 0, ended: 'stopped'});
    for (const same of [async () => null, async () => { throw new Error('offline'); }]) {
      expect(await deleteAll({deleteFromBin}, asked(many(2)), {same})).toMatchObject({deleted: 0, ended: 'unchecked', left: {length: 2}});
    }
    expect(deleteFromBin).not.toHaveBeenCalled();
    // A restore takes nothing away: it goes on, and finds out itself.
    const undeleteRecord = vi.fn(async () => ({lookupsRestored: null}));
    await createStay(async () => null).begin({undeleteRecord}, [{id: 'a', object: 'custom:job', name: 'a', version: 1, rows: ['a']}], {picked: [], several: false, names: new Map(), featureOff: new Set()}).done;
    expect(undeleteRecord).toHaveBeenCalledTimes(1);
  });

  it.each([
    [new ObjectsApiError('unavailable', 'auth.unauthenticated'), 'signed_out', 150, 0, false],
    [new ObjectsApiError('conflict', 'storage.workspace_locked'), 'locked', 150, 0, false],
    [new ObjectsApiError('denied', 'auth.permission_denied'), 'denied', 150, 0, false],
    [new ObjectsApiError('invalid', 'validation.failed'), 'refused', 150, 0, false],
    [new ObjectsApiError('unavailable'), 'unanswered', 50, 100, true],
    [new ObjectsApiError('unavailable', 'platform.unavailable'), 'unanswered', 50, 100, false],
  ] as const)('sends nothing more after %s', async (reason, ended, left, unanswered, mayFinish) => {
    const deleteFromBin = vi.fn(async () => { throw reason; });
    const result = await deleteAll({deleteFromBin}, asked(many(150)));
    expect(deleteFromBin).toHaveBeenCalledTimes(1);
    expect([result.ended, result.left.length, result.unanswered.length, result.mayFinish]).toEqual([ended, left, unanswered, mayFinish]);
  });

  it('stops when the server failed part of the way, and says what was not tried', async () => {
    const deleteFromBin = answering(records => records.map(({id}, index) => index < 2 ? gone(id) : stays(id, 'platform.unavailable')));
    const result = await deleteAll({deleteFromBin}, asked(many(103)));
    expect(deleteFromBin).toHaveBeenCalledTimes(1);
    expect([result.deleted, result.ended, result.left.length, result.kept.length]).toEqual([2, 'unavailable', 101, 0]);
  });

  it('finds out what became of records nobody answered about without deleting any', async () => {
    const previewBinDeletion = vi.fn(async (records: readonly {id: string}[]) => ({fates: records.map(({id}) => id === 'r0' ? stays(id, 'resource.unavailable') : id === 'r1' ? stays(id, 'recycle_bin.restored') : gone(id)), linked: 0}));
    const after = await afterSilence({previewBinDeletion}, many(3));
    expect([after.gone, after.kept.map(({row: item}) => item), after.there, after.unknown].map(rows => rows.map(({id}) => id))).toEqual([['r0'], ['r1'], ['r2'], []]);
    expect((await afterSilence({previewBinDeletion: async () => { throw new ObjectsApiError('unavailable'); }}, many(2))).unknown).toHaveLength(2);
  });
});

describe('emptying', () => {
  const asks = {cutoff: '2026-12-24T10:15:00.123456Z', count: 214, fingerprint: 'f'};
  const batches = (...answers: (BinBatch | Error)[]) => vi.fn(async (_: {cutoff: string; count: number; fingerprint: string} | {cutoff: string; count: number; cursor: string}) => { const next = answers.shift(); if (!next || next instanceof Error) throw next ?? new Error('one too many'); return next; });
  const batch = (deleted: number, remaining: number, nextCursor: string | null, featureOff = 0): BinBatch => ({deleted, remaining, nextCursor, featureOff});

  it('sends each batch what the last one left, and goes on after one that deleted nothing', async () => {
    const emptyBin = batches(batch(103, 111, 'a', 2), batch(0, 111, 'b'), batch(110, 1, null));
    const at = vi.fn();
    expect(await emptyAll({emptyBin}, asks, {at})).toMatchObject({deleted: 213, featureOff: 2, remaining: 1, ended: null});
    expect(emptyBin.mock.calls.map(([sent]) => sent)).toEqual([asks, {cutoff: asks.cutoff, count: 111, cursor: 'a'}, {cutoff: asks.cutoff, count: 111, cursor: 'b'}]);
    expect(at.mock.calls).toEqual([[103], [103], [213]]);
  });

  it('ends at a changed bin, an answer that never came, a lock and Stop, with what it did', async () => {
    for (const [reason, ended] of [[new ObjectsApiError('conflict', 'recycle_bin.changed'), 'changed'], [new ObjectsApiError('unavailable'), 'unanswered'], [new ObjectsApiError('conflict', 'storage.workspace_locked'), 'locked']] as const) {
      expect(await emptyAll({emptyBin: batches(batch(100, 114, 'a'), reason)}, asks)).toMatchObject({deleted: 100, featureOff: 0, remaining: 114, ended});
    }
    let done = false;
    expect(await emptyAll({emptyBin: batches(batch(100, 114, 'a'))}, asks, {at: () => { done = true; }, stopped: () => done})).toMatchObject({deleted: 100, ended: 'stopped'});
    expect(await emptyAll({emptyBin: batches()}, asks, {same: async () => false})).toMatchObject({deleted: 0, ended: 'another'});
  });

  it('never asks twice from one place', async () => {
    const emptyBin = batches(batch(1, 5, 'a'), batch(1, 4, 'a'));
    expect((await emptyAll({emptyBin}, asks)).deleted).toBe(2);
  });
});

describe('the routes', () => {
  it('carries what was shown, and refuses an answer about other records or without a number', async () => {
    const answers: unknown[] = [];
    const calls: [string, RequestInit | undefined][] = [];
    const client = createObjectsApiClient('w1', async (url, init) => { calls.push([String(url), init]); return new Response(JSON.stringify(answers.shift())); });
    const records = [{object: 'custom:job', id: 'a', version: 4}];
    answers.push({data: [{object: 'custom:job', id: 'a', linked: 3}], linked: 3});
    expect(await client.previewBinDeletion(records)).toEqual({fates: [gone('a', 3)], linked: 3});
    expect([calls[0]?.[0], calls[0]?.[1]?.method, calls[0]?.[1]?.body]).toEqual(['/api/v1/workspaces/w1/recycle-bin/delete/preview', 'POST', JSON.stringify({records})]);
    answers.push({data: [{object: 'custom:job', id: 'a', deleted: false, error: {code: 'recycle_bin.restored'}}], deleted: 0});
    expect(await client.deleteFromBin([{...records[0]!, linked: 3}])).toEqual({fates: [stays('a', 'recycle_bin.restored')], deleted: 0});
    expect([calls[1]?.[0], calls[1]?.[1]?.body]).toEqual(['/api/v1/workspaces/w1/recycle-bin/delete', JSON.stringify({records: [{...records[0], linked: 3}]})]);
    answers.push({deleted: 1, feature_off: 2, remaining: 3, next_cursor: 'n'});
    expect(await client.emptyBin({cutoff: 'c', count: 4, fingerprint: 'f'})).toEqual({deleted: 1, featureOff: 2, remaining: 3, nextCursor: 'n'});
    expect([calls[2]?.[0], calls[2]?.[1]?.body]).toEqual(['/api/v1/workspaces/w1/recycle-bin/empty', JSON.stringify({cutoff: 'c', count: 4, fingerprint: 'f'})]);
    for (const wrong of [{data: [], linked: 0}, {data: [{id: 'b', linked: 0}], linked: 0}, {data: [{id: 'a'}], linked: 0}, {data: [{id: 'a', linked: 0}]}, null]) {
      answers.push(wrong);
      await expect(client.previewBinDeletion(records)).rejects.toThrow();
    }
    // Only a deletion that says so counts as one.
    for (const fate of [{id: 'a', linked: 0}, {id: 'a', linked: 0, deleted: false}]) {
      answers.push({data: [fate], deleted: 1});
      await expect(client.deleteFromBin([{...records[0]!, linked: 0}])).rejects.toThrow();
    }
    answers.push({data: [{id: 'a', linked: 0, deleted: true}], deleted: 1});
    expect((await client.deleteFromBin([{...records[0]!, linked: 0}])).fates).toEqual([gone('a')]);
    expect(() => binToEmptyFromApi({cutoff: 'c', fingerprint: 'f', count: 3, linked: 0, unrestorable: 0})).toThrow();
    for (const fingerprint of [undefined, '', 7]) expect(() => binToEmptyFromApi({cutoff: 'c', fingerprint, count: 3, linked: 0, unrestorable: 0, staying: 0})).toThrow();
    expect(binToEmptyFromApi({cutoff: 'c', fingerprint: 'f', count: 3, linked: 0, unrestorable: 0, staying: 0}).fingerprint).toBe('f');
  });
});
