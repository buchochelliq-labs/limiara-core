/**
 * Deleting for good from the workspace's one recycle bin, and emptying it
 * (ADR 0056 §5): the questions, and the requests that follow a yes.
 */
import {within} from '../shell/within';
import {ObjectsApiError, type ObjectsClient} from './api';
import {ANSWER_MS, isUnsure, mayFinish, type BinRow} from './bin';

/** A record of the bin as the member saw it. */
export type BinChoice = {object: string; id: string; version: number};
/** What became of one record, or would: `linked` others go with it, or it stays, with the server's code. */
export type BinFate = {id: string; linked: number; code: null} | {id: string; linked: 0; code: string};
/** `linked` counts each record that goes with those chosen once, and none that was chosen. */
export type BinPreview = {fates: BinFate[]; linked: number};
/** `deleted` counts every record that went, the linked ones included. */
export type BinDeletion = {fates: BinFate[]; deleted: number};
/** What emptying the bin would take, at the moment `cutoff`. */
export type BinToEmpty = {
  cutoff: string;
  /** Which records were counted, sent back with the answer; it says nothing by itself. */
  fingerprint: string;
  count: number;
  /** Of those, the ones deleted with another in the bin. */
  linked: number;
  /** Of those, the ones of deleted objects, which the list does not show. */
  unrestorable: number;
  /** Not counted: they are tied to a feature that is turned off. */
  staying: number;
};
/** The first request names what the member was asked about; each later one goes on where the last ended. */
export type EmptyRequest = {cutoff: string; count: number} & ({fingerprint: string} | {cursor: string});
export type BinBatch = {deleted: number; featureOff: number; remaining: number; nextCursor: string | null};

export type RemovalClient = Pick<ObjectsClient, 'previewBinDeletion' | 'deleteFromBin' | 'binToEmpty' | 'emptyBin'>;

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
/** A question must not be asked, nor an outcome told, with a number that was not sent. */
function counted(value: Record<string, unknown>, name: string): number {
  const count = value[name];
  if (typeof count !== 'number' || !Number.isInteger(count) || count < 0) throw new ObjectsApiError('unavailable');
  return count;
}

/** One answer for each record sent, in their order; anything else says nothing about any of them. `went`: they count as deleted only where it says so. */
function fatesFromApi(value: Record<string, unknown>, sent: readonly BinChoice[], went: boolean): BinFate[] {
  const {data} = value;
  if (!Array.isArray(data) || data.length !== sent.length) throw new ObjectsApiError('unavailable');
  return sent.map(({id}, index) => {
    const fate: unknown = data[index];
    if (!isObject(fate) || fate.id !== id) throw new ObjectsApiError('unavailable');
    if (isObject(fate.error)) return {id, linked: 0, code: typeof fate.error.code === 'string' ? fate.error.code : ''};
    if (went && fate.deleted !== true) throw new ObjectsApiError('unavailable');
    return {id, linked: counted(fate, 'linked'), code: null};
  });
}
export function binPreviewFromApi(value: unknown, sent: readonly BinChoice[]): BinPreview {
  if (!isObject(value)) throw new ObjectsApiError('unavailable');
  return {fates: fatesFromApi(value, sent, false), linked: counted(value, 'linked')};
}
export function binDeletionFromApi(value: unknown, sent: readonly BinChoice[]): BinDeletion {
  if (!isObject(value)) throw new ObjectsApiError('unavailable');
  return {fates: fatesFromApi(value, sent, true), deleted: counted(value, 'deleted')};
}
export function binToEmptyFromApi(value: unknown): BinToEmpty {
  if (!isObject(value) || typeof value.cutoff !== 'string' || !value.cutoff || typeof value.fingerprint !== 'string' || !value.fingerprint) throw new ObjectsApiError('unavailable');
  return {cutoff: value.cutoff, fingerprint: value.fingerprint, count: counted(value, 'count'), linked: counted(value, 'linked'), unrestorable: counted(value, 'unrestorable'), staying: counted(value, 'staying')};
}
export function binBatchFromApi(value: unknown): BinBatch {
  if (!isObject(value)) throw new ObjectsApiError('unavailable');
  return {deleted: counted(value, 'deleted'), featureOff: counted(value, 'feature_off'), remaining: counted(value, 'remaining'), nextCursor: typeof value.next_cursor === 'string' && value.next_cursor ? value.next_cursor : null};
}

/** Records one request names at most. */
export const REMOVE_AT_ONCE = 100;
/** How long a deletion may go without an answer: a hundred records, each with all that goes with it. */
export const REMOVE_MS = 120_000;

const inParts = <Item>(items: readonly Item[]): Item[][] => Array.from({length: Math.ceil(items.length / REMOVE_AT_ONCE)}, (_, part) => items.slice(part * REMOVE_AT_ONCE, (part + 1) * REMOVE_AT_ONCE));
const choice = ({object, id, version}: BinRow): BinChoice => ({object, id, version});

/** A record that stays, or was not found, with the server's code. */
export type Kept = {row: BinRow; code: string};
/** What a question is about. */
export type Removal = {
  /** The records that would go, each with how many go with it. */
  going: {row: BinRow; linked: number}[];
  /** What the answer already says cannot go. */
  kept: Kept[];
  linked: number;
  /** The linked ones were counted in several requests: one tied to records of two of them is in both counts. */
  atMost: boolean;
};

/** Asks what deleting `rows` for good would take; all of it, before any question. */
export async function previewRemoval(client: Pick<RemovalClient, 'previewBinDeletion'>, rows: readonly BinRow[], signal?: AbortSignal): Promise<Removal> {
  const parts = inParts(rows);
  const removal: Removal = {going: [], kept: [], linked: 0, atMost: false};
  for (const part of parts) {
    const {fates, linked} = await within(ANSWER_MS, signal, ended => client.previewBinDeletion(part.map(choice), ended));
    removal.linked += linked;
    for (const [index, row] of part.entries()) {
      const fate = fates[index];
      if (!fate) throw new ObjectsApiError('unavailable');
      if (fate.code === null) removal.going.push({row, linked: fate.linked});
      else removal.kept.push({row, code: fate.code});
    }
  }
  removal.atMost = parts.length > 1 && removal.linked > 0;
  return removal;
}

/**
 * What to ask again about records that stayed because more would go with them
 * than was shown: only those with a higher number now, counted without the
 * rest. The server says the same of a record it keeps for another reason, and
 * the same question would come back for ever. Null when there is nothing new to ask.
 */
export async function previewAgain(client: Pick<RemovalClient, 'previewBinDeletion'>, shown: Removal['going'], signal?: AbortSignal): Promise<Removal | null> {
  let ask = shown;
  while (ask.length > 0) {
    const removal = await previewRemoval(client, ask.map(({row}) => row), signal);
    const higher = ask.filter(({row, linked}) => removal.going.some(now => now.row.id === row.id && now.linked > linked));
    if (higher.length === ask.length) return removal;
    ask = higher;
  }
  return null;
}

/** Why a run ended before it was through; `unchecked` when nobody could say who is signed in. */
export type RemovalEnd = 'signed_out' | 'another' | 'unchecked' | 'stopped' | 'locked' | 'denied' | 'unanswered' | 'unavailable' | 'refused';

function endOf(reason: unknown): RemovalEnd {
  if (reason instanceof ObjectsApiError) {
    if (reason.code === 'auth.unauthenticated') return 'signed_out';
    if (reason.code === 'storage.workspace_locked') return 'locked';
    if (reason.reason === 'denied') return 'denied';
  }
  return isUnsure(reason) ? 'unanswered' : 'refused';
}

export type RemovalControls = {
  stopped?: () => boolean;
  /** Whether the member is still the one signed in, asked before each request; null when nobody could say. */
  same?: () => Promise<boolean | null>;
  /** Told how many records have gone. */
  at?: (deleted: number) => void;
};

/** Why the next request may not be sent. */
async function barred({stopped, same}: RemovalControls): Promise<RemovalEnd | null> {
  if (stopped?.()) return 'stopped';
  const who = same ? await same().catch(() => null) : true;
  if (who !== true) return who === null ? 'unchecked' : 'another';
  return stopped?.() ? 'stopped' : null;
}

export type DeletionResult = {
  /** The chosen records that went. */
  gone: BinRow[];
  /** Every record that went, the linked ones included. */
  deleted: number;
  kept: Kept[];
  /** Sent, and nobody said what became of them. */
  unanswered: BinRow[];
  /** The server may still be at them: nothing of it answered. */
  mayFinish: boolean;
  /** What was not tried. */
  left: BinRow[];
  ended: RemovalEnd | null;
};

/**
 * Deletes for good what the member was asked about, with the counts they
 * were shown. A record that stays stops nothing; anything that would keep
 * the next request from working, or leaves open what this one did, does.
 */
export async function deleteAll(client: Pick<RemovalClient, 'deleteFromBin'>, going: Removal['going'], controls: RemovalControls = {}): Promise<DeletionResult> {
  const result: DeletionResult = {gone: [], deleted: 0, kept: [], unanswered: [], mayFinish: false, left: [], ended: null};
  const parts = inParts(going);
  const from = (part: number) => parts.slice(part).flat().map(({row}) => row);
  for (const [at, part] of parts.entries()) {
    const ended = await barred(controls);
    if (ended) return {...result, left: from(at), ended};
    let answer: BinDeletion;
    try {
      answer = await within(REMOVE_MS, undefined, () => client.deleteFromBin(part.map(({row, linked}) => ({...choice(row), linked}))));
    } catch (reason) {
      const ended = endOf(reason);
      return ended === 'unanswered' ? {...result, unanswered: part.map(({row}) => row), mayFinish: mayFinish(reason), left: from(at + 1), ended} : {...result, left: from(at), ended};
    }
    // Linked records that went in earlier requests. One of them that was chosen too is not there any more, as was asked.
    let taken = result.deleted - result.gone.length;
    result.deleted += answer.deleted;
    const untried: BinRow[] = [];
    for (const [index, {row}] of part.entries()) {
      const code = answer.fates[index]?.code;
      if (code === null) result.gone.push(row);
      else if (code === 'resource.unavailable' && taken > 0) { result.gone.push(row); taken -= 1; }
      else if (code === 'platform.unavailable') untried.push(row);
      else result.kept.push({row, code: code ?? ''});
    }
    controls.at?.(result.deleted);
    if (untried.length > 0) return {...result, left: [...untried, ...from(at + 1)], ended: 'unavailable'};
  }
  return result;
}

export type EmptyingResult = {
  deleted: number;
  /** Passed over, tied to a feature that is turned off. */
  featureOff: number;
  /** What the last answer left of what was asked about. */
  remaining: number;
  /** `changed`: the bin no longer held what the question said, so the rest was not deleted. */
  ended: RemovalEnd | 'changed' | null;
  /** With `unanswered`: nothing of the server answered, so it may still be at it. */
  mayFinish: boolean;
};

/** Empties the bin of what the member was asked about, batch after batch. */
export async function emptyAll(client: Pick<RemovalClient, 'emptyBin'>, {cutoff, count, fingerprint}: Pick<BinToEmpty, 'cutoff' | 'count' | 'fingerprint'>, controls: RemovalControls = {}): Promise<EmptyingResult> {
  const result: EmptyingResult = {deleted: 0, featureOff: 0, remaining: count, ended: null, mayFinish: false};
  let cursor: string | null = null;
  do {
    const ended = await barred(controls);
    if (ended) return {...result, ended};
    const asked: string | null = cursor;
    let batch: BinBatch;
    try {
      batch = await within(REMOVE_MS, undefined, () => client.emptyBin({cutoff, count: result.remaining, ...(asked === null ? {fingerprint} : {cursor: asked})}));
    } catch (reason) {
      return {...result, ended: reason instanceof ObjectsApiError && reason.code === 'recycle_bin.changed' ? 'changed' : endOf(reason), mayFinish: mayFinish(reason)};
    }
    result.deleted += batch.deleted;
    result.featureOff += batch.featureOff;
    result.remaining = batch.remaining;
    controls.at?.(result.deleted);
    // A cursor that does not move on would ask for ever.
    cursor = batch.nextCursor === asked ? null : batch.nextCursor;
  } while (cursor !== null);
  return result;
}

/** What became of records nobody answered about, asked with the question that deletes nothing. */
export async function afterSilence(client: Pick<RemovalClient, 'previewBinDeletion'>, rows: readonly BinRow[]): Promise<{gone: BinRow[]; there: BinRow[]; unknown: BinRow[]; kept: Kept[]}> {
  try {
    const {going, kept} = await previewRemoval(client, rows);
    return {gone: kept.filter(({code}) => code === 'resource.unavailable').map(({row}) => row), there: going.map(({row}) => row), unknown: [], kept: kept.filter(({code}) => code !== 'resource.unavailable')};
  } catch {
    return {gone: [], there: [], unknown: [...rows], kept: []};
  }
}
