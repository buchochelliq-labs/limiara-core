/**
 * The workspace's one recycle bin (ADR 0056): the rows a server or a device
 * answers, the order several are restored in, and the restores themselves.
 */
import {within} from '../shell/within';
import {ObjectsApiError, type LookupRestore, type ObjectsClient, type RestoredRecord, type UserReference} from './api';

export type BinSort = '-deleted_at' | 'deleted_at' | 'name';

export type BinQuery = {
  /** One object, by API name. */
  type?: string;
  search?: string;
  /** Only what the member deleted. */
  mine?: boolean;
  sort?: BinSort;
  cursor?: string;
  limit?: number;
};

/** A deleted master the member may restore, and then the record with it. */
export type BinMaster = {id: string; object: string; label: string; name: string; version: number};

export type BinRow = {
  id: string;
  object: string;
  label: string;
  name: string;
  version: number;
  deletedAt: string;
  deletedBy: UserReference;
  /** The day it is kept until, or null when there is none. */
  keptUntil: string | null;
  /** Why there is no day, where the member may know. */
  keptReason: 'no_removal_date' | 'feature_off' | null;
  /** Whether the member may restore it now, by itself. */
  canRestore: boolean;
  /** Records deleted with it that come back with it. */
  linked: number;
  /**
   * What keeps it from coming back alone: a master to restore first, or
   * `unnamed`, something of which the member is told nothing. That may be
   * deleted, or be hidden with a feature turned off; the answer is the same.
   */
  belongsTo: BinMaster | 'unnamed' | null;
};

export type BinPage = {rows: BinRow[]; nextCursor: string | null};

export type BinType = {object: string; label: string; pluralLabel: string};

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isDate = (value: unknown): value is string => typeof value === 'string' && !Number.isNaN(Date.parse(value));

function masterFromApi(value: unknown): BinRow['belongsTo'] {
  if (value === null || value === undefined) return null;
  if (!isObject(value) || value.can_restore !== true || typeof value.id !== 'string' || typeof value.object !== 'string' || typeof value.name !== 'string' || typeof value.version !== 'number') return 'unnamed';
  return {id: value.id, object: value.object, label: typeof value.label === 'string' ? value.label : '', name: value.name, version: value.version};
}

function rowFromApi(value: unknown): BinRow {
  if (!isObject(value) || typeof value.id !== 'string' || typeof value.object !== 'string' || typeof value.name !== 'string' || typeof value.version !== 'number' || !isDate(value.deleted_at)) throw new ObjectsApiError('unavailable');
  const by = isObject(value.deleted_by) && typeof value.deleted_by.id === 'string' ? {id: value.deleted_by.id, ...(typeof value.deleted_by.name === 'string' ? {name: value.deleted_by.name} : {})} : null;
  const belongsTo = masterFromApi(value.belongs_to);
  return {
    id: value.id,
    object: value.object,
    label: typeof value.label === 'string' ? value.label : '',
    name: value.name,
    version: value.version,
    deletedAt: value.deleted_at,
    deletedBy: by,
    keptUntil: isDate(value.kept_until) ? value.kept_until : null,
    keptReason: value.kept_reason === 'no_removal_date' || value.kept_reason === 'feature_off' ? value.kept_reason : null,
    canRestore: value.can_restore === true && belongsTo === null,
    linked: typeof value.linked === 'number' && value.linked > 0 ? value.linked : 0,
    belongsTo,
  };
}

/** An answer of an unexpected shape is a failure, never a bin that looks empty. */
export function binPageFromApi(value: unknown): BinPage {
  if (!isObject(value) || !Array.isArray(value.data)) throw new ObjectsApiError('unavailable');
  return {rows: value.data.map(rowFromApi), nextCursor: typeof value.next_cursor === 'string' && value.next_cursor ? value.next_cursor : null};
}

export function binTypesFromApi(value: unknown): BinType[] {
  if (!isObject(value) || !Array.isArray(value.data)) throw new ObjectsApiError('unavailable');
  return value.data.flatMap(type => isObject(type) && typeof type.object === 'string' && typeof type.label === 'string'
    ? [{object: type.object, label: type.label, pluralLabel: typeof type.plural_label === 'string' ? type.plural_label : type.label}] : []);
}

/** The parameters of `GET .../recycle-bin/records`. */
export function binParams({type, search, mine, sort, cursor, limit}: BinQuery): URLSearchParams {
  const params = new URLSearchParams();
  if (type) params.set('type', type);
  if (search) params.set('search', search);
  if (mine) params.set('deleted_by', 'me');
  if (sort) params.set('sort', sort);
  if (limit !== undefined) params.set('limit', String(limit));
  if (cursor) params.set('cursor', cursor);
  return params;
}

/** Requests a read may spend on finding little before the member is asked whether to keep looking. */
const PATIENCE = 20;

/**
 * Reads until `want` rows are found or the bin ends: a search looks through
 * a part of the bin in each request, and can answer fewer rows, or none,
 * with a cursor to carry on from. A read that finds little stops after a
 * bounded number of requests, with the cursor it reached.
 */
export async function readBin(client: Pick<ObjectsClient, 'listBin'>, query: BinQuery, want: number, signal?: AbortSignal, found?: (rows: BinRow[], nextCursor: string) => void): Promise<BinPage> {
  const rows: BinRow[] = [];
  let cursor = query.cursor;
  const most = PATIENCE + Math.ceil(want / (query.limit ?? want));
  for (let asked = 1; ; asked += 1) {
    const page = await client.listBin({...query, cursor}, signal);
    if (signal?.aborted) throw new DOMException('The read was ended.', 'AbortError');
    const known = new Set(rows.map(row => row.id));
    rows.push(...page.rows.filter(row => !known.has(row.id)));
    if (!page.nextCursor || page.nextCursor === cursor || rows.length >= want || asked >= most) return {rows, nextCursor: page.nextCursor === cursor ? null : page.nextCursor};
    cursor = page.nextCursor;
    found?.([...rows], cursor);
  }
}

/** One record to restore. */
export type RestoreStep = {
  id: string;
  object: string;
  name: string;
  version: number;
  /** The rows it is restored for: itself, or the details that need a master the page does not show. */
  rows: string[];
};

/** Whether the row can be restored, alone or with its master. */
export const isRestorable = (row: BinRow): boolean => row.canRestore || (row.belongsTo !== null && row.belongsTo !== 'unnamed');

/**
 * What restoring `chosen` restores, in order (ADR 0056 §4): the latest
 * deleted first, and a record's own master always before it. A deletion
 * clears the links of records still live, so only the reverse order finds
 * each link's record back.
 *
 * A master nobody chose comes too, since its detail cannot come back
 * without it. `shown` says when it was deleted; one the page does not show
 * goes first, as it was deleted after its detail.
 */
export function restoreSteps(chosen: readonly BinRow[], shown: readonly BinRow[] = chosen): RestoreStep[] {
  const steps = new Map<string, RestoreStep & {at: number; master?: string}>();
  for (const row of chosen) {
    if (!isRestorable(row)) continue;
    const master = row.belongsTo === 'unnamed' ? null : row.belongsTo;
    steps.set(row.id, {id: row.id, object: row.object, name: row.name, version: row.version, rows: [row.id], at: Date.parse(row.deletedAt), ...(master ? {master: master.id} : {})});
  }
  for (const row of chosen) {
    if (row.belongsTo === null || row.belongsTo === 'unnamed') continue;
    const {id, object, name, version} = row.belongsTo;
    const step = steps.get(id);
    if (!step) {
      const known = shown.find(item => item.id === id);
      steps.set(id, {id, object, name, version, rows: known ? [id] : [row.id], at: known ? Date.parse(known.deletedAt) : Infinity});
    } else if (step.at === Infinity) step.rows.push(row.id);
  }
  const ordered: RestoreStep[] = [];
  const placed = new Set<string>();
  const place = (step: RestoreStep & {at: number; master?: string}) => {
    if (placed.has(step.id)) return;
    placed.add(step.id);
    const master = step.master === undefined ? undefined : steps.get(step.master);
    if (master) place(master);
    ordered.push({id: step.id, object: step.object, name: step.name, version: step.version, rows: step.rows});
  };
  [...steps.values()].sort((one, other) => one.at === other.at ? 0 : other.at - one.at).forEach(place);
  return ordered;
}

/** How long a restore, or a read after it, may go without an answer. */
export const ANSWER_MS = 30_000;

export type RestoreFailure = {step: RestoreStep; reason: unknown};

export type RestoreResult = {
  restored: RestoreStep[];
  failures: RestoreFailure[];
  /** What was not tried, since the run ended before it. */
  left: RestoreStep[];
  /** Why the run ended early, if it did. */
  ended: 'signed_out' | 'another' | 'stopped' | null;
  /** How many came back archived, as they were before they were deleted. */
  archived: number;
  /** What became of links to the restored records; null when nobody said, as on a synced device. */
  links: LookupRestore | null;
};

/**
 * Restores each record with a request of its own, one after another. A
 * record's failure stops nothing else; a session that ended does, since
 * every other request would fail alike, and so does another member's, who
 * asked for none of this. So does a restore that went unanswered or found
 * the server unavailable: it may work yet, and if a record it links to came
 * back first, the engine would forget that link.
 * `at` is told which one starts.
 */
export async function restoreAll(client: {undeleteRecord(apiName: string, id: string, version: number): Promise<Pick<RestoredRecord, 'lookupsRestored'> & {archivedAt?: string | null}>}, steps: readonly RestoreStep[], {stopped, same, at}: {stopped?: () => boolean; same?: () => Promise<boolean>; at?: (step: number) => void} = {}): Promise<RestoreResult> {
  const result: RestoreResult = {restored: [], failures: [], left: [], ended: null, archived: 0, links: null};
  for (const [index, step] of steps.entries()) {
    if (stopped?.()) return {...result, left: steps.slice(index), ended: 'stopped'};
    if (same && !await same()) return {...result, left: steps.slice(index), ended: 'another'};
    if (stopped?.()) return {...result, left: steps.slice(index), ended: 'stopped'};
    at?.(index + 1);
    try {
      const {lookupsRestored, archivedAt} = await within(ANSWER_MS, undefined, () => client.undeleteRecord(step.object, step.id, step.version));
      result.restored.push(step);
      if (archivedAt) result.archived += 1;
      if (lookupsRestored) result.links = {restored: (result.links?.restored ?? 0) + lookupsRestored.restored, skipped: (result.links?.skipped ?? 0) + lookupsRestored.skipped};
    } catch (reason) {
      if (reason instanceof ObjectsApiError && reason.code === 'auth.unauthenticated') return {...result, left: steps.slice(index), ended: 'signed_out'};
      result.failures.push({step, reason});
      const rest = steps.slice(index + 1);
      if (rest.length > 0 && isUnsure(reason)) return {...result, left: rest, ended: 'stopped'};
    }
  }
  return result;
}

/** Whether a failure leaves open that the record was restored: nobody answered, or not with a refusal. */
export const isUnsure = (reason: unknown): boolean => !(reason instanceof ObjectsApiError) || reason.reason === 'unavailable';

/** Whether the server may still finish: nothing of it answered, but perhaps something on the way. */
export const mayFinish = (reason: unknown): boolean => isUnsure(reason) && !(reason instanceof ObjectsApiError && reason.code !== '');

/** Whether a record is in the bin, looked up by its name; null when that cannot be told. */
export async function isInBin(client: Pick<ObjectsClient, 'listBin'>, {id, object, name}: {id: string; object: string; name: string}, signal?: AbortSignal): Promise<boolean | null> {
  try {
    const page = await client.listBin({type: object, search: [...name.trim()].slice(0, 100).join(''), limit: 200}, signal);
    if (page.rows.some(row => row.id === id)) return true;
    return page.nextCursor ? null : false;
  } catch {
    return null;
  }
}

/** Whether a name has a character that can be seen; one of spaces and invisible marks has none. */
export const isSeen = (name: string): boolean => /[^\p{Cc}\p{Cf}\p{Z}\p{Default_Ignorable_Code_Point}\u2800]/u.test(name);
