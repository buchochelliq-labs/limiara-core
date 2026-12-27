// Dashboard cards (ADR 0041 §5): what one card of an app's Today home
// shows, answered by the engine as the member through
// `GET /api/v1/workspaces/{id}/dashboard-cards/{card id}`, on the server
// and through the phone's device bridge. Every value in an answer is data
// from a plugin's declaration and the member's records: it is checked here
// and rendered as text, never as markup.

import {languageFetch} from '../i18n/request';
import {within} from '../shell/within';
import {isLocalRoute} from '../shell/data';
import type {AppCardPresentation} from '../shell/types';
import {ObjectsApiError, preparedMessageFromApi, problemError, recordCallFromApi, reportCharts, type PreparedMessage, type QueryColumn, type RecordCall, type ReportChart} from '../objects/api';

export {preparedMessageFromApi, type PreparedMessage} from '../objects/api';

/** The most records a `list` card shows. */
export const MAX_CARD_RECORDS = 10;
/** The most rows a `report` card shows. */
export const MAX_REPORT_CARD_ROWS = 50;
/** The most fields shown beside a record's name. */
export const MAX_CARD_FIELDS = 3;
/** The most quick actions a `next` card offers. */
export const MAX_CARD_ACTIONS = 3;
/** The most checklist items a `next` card shows. */
export const MAX_CHECKLIST_ITEMS = 50;

/** One field beside a record's name: its API name, its label as it is now, and its value as the engine answers it. */
export type CardField = {key: string; label: string; value: unknown};

/** A record a `list` or `next` card shows. */
export type CardRecord = {
  id: string;
  /** The record's name as text; empty when it has none. */
  name: string;
  /** The record's page, or `null` when the answer named no path on this origin. */
  route: string | null;
  fields: CardField[];
  /** For `next`, the record's first address the member can read; for a `list` with a map, the one it is placed by. As the engine answers it. */
  address?: unknown;
  /** For `next`: the record's version, which its quick actions expect. */
  version?: number;
  /** For `next`: fields of the record one of its lookups points at, as the member reads them. */
  through?: CardThroughField[];
  /** For `next`: whom the card's Call dials, as the record's own page does. */
  call?: RecordCall;
  /** For a `list` with a map: when the record starts and ends, and how far along it is. */
  map?: CardRecordOnMap;
};

/** What a map says of a record beside its name and address, as the engine answers it. */
export type CardRecordOnMap = {starts: unknown; ends: unknown; status: unknown};

/**
 * How a `list` card's records are shown on a map (ADR 0041 §10), on a
 * device that has one: their object, and the API names of the fields. The
 * engine answers it only to a member who can read them.
 */
export type CardMap = {object: string; address: string; starts: string; status: string};

/** A field a `next` card shows through its record's lookup: its type says how to show it. */
export type CardThroughField = {key: string; label: string; type: string; value: unknown};

/** The most fields a `next` card shows through its lookup. */
export const MAX_THROUGH_FIELDS = 3;

/** A field a quick action asks for, beyond what it sets itself. */
export type CardActionField = {key: string; label: string; type: string};

/**
 * An update quick action (ADR 0032) a `next` card offers on its record: the
 * engine offers only those the member may run on it now.
 */
export type CardAction = {name: string; label: string; fields: CardActionField[]; confirm?: boolean; /** Whether the action prepares a message for the member to send from their own phone once it has run (ADR 0041 §9). */ message?: boolean};

/**
 * The way to a `next` card's record, while the member is on it: an action
 * its object declares a journey for was run, and the record still says so
 * (ADR 0041 §10). The engine answers it only on a phone.
 */
export type CardJourney = {
  /** The record's object, and the action that started it. */
  object: string;
  action: string;
  /** The address the member travels to, as a key the card gives, and what it holds, as they read it: the record's own, or the one that stands in for it. */
  address: string;
  to?: unknown;
  /** Whether the action prepares a message, which may be sent again. */
  message: boolean;
  /** The action that takes it back, when the member may run it now. */
  undo?: CardAction;
};

/** One item of a `next` card's checklist, as the member reads it. */
export type CardChecklistItem = {id: string; name: string; done: boolean; required: boolean; version: number; editable: boolean};

/** A `next` card's checklist: the items' object and the boolean field a tick sets. */
export type CardChecklist = {object: string; done: string; items: CardChecklistItem[]};

/** A `count` card's comparison period: its declared label, such as "yesterday", and its count. */
export type CardCompare = {label: string; count: number};

/** The longest comparison label shown; the manifest allows 40 characters. */
export const MAX_COMPARE_LABEL = 40;

/** The saved report a `report` card shows. */
export type CardReport = {id: string; name: string; chart: ReportChart; labelColumn: string | null; valueColumn: string | null};

/** What a card shows, by presentation. */
export type CardBody =
  | {presentation: 'list'; records: CardRecord[]; map?: CardMap}
  | {presentation: 'count'; count: number; compare?: CardCompare}
  | {presentation: 'next'; record: CardRecord | null; actions?: CardAction[]; checklist?: CardChecklist; journey?: CardJourney}
  | {presentation: 'report'; report: CardReport; columns: QueryColumn[]; rows: Record<string, unknown>[]};

/**
 * Why a card could not be shown: `missing` is a card that does not exist or
 * that the member may not use (`404 resource.unavailable`), which the home
 * leaves out without a trace; `invalid` is an answer of an unexpected shape;
 * `refused` is a member signed out, without permission or locked out until
 * the phone syncs, and any other refusal; `locked` is a locked phone whose
 * files cannot be read until it is unlocked; `unavailable` is a failure that
 * may pass, of the connection or the server.
 */
export type CardLoadError = 'missing' | 'invalid' | 'refused' | 'locked' | 'unavailable';

export class DashboardCardsError extends Error {
  constructor(readonly reason: CardLoadError) {
    super(reason === 'missing' ? 'This card is not available.' : reason === 'invalid' ? 'The card answered something unexpected.' : 'The card could not be loaded.');
  }
}

export type DashboardCardsClient = {
  /** Answers one card as the member; `presentation` is what the app offered it as. */
  card(id: string, presentation: AppCardPresentation, signal?: AbortSignal): Promise<CardBody>;
  /**
   * Runs a quick action on a `next` card's record as the member, at the
   * version they read; fails with an {@link ObjectsApiError}. Without it,
   * the card offers no actions.
   */
  runAction?(object: string, record: string, action: string, version: number, values: Record<string, unknown>): Promise<void>;
  /**
   * The message `action` prepares for the record, written by the engine as
   * the member in `locale`; nothing is sent or saved. Without it, an action
   * only saves.
   */
  prepareMessage?(object: string, record: string, action: string, locale: string): Promise<PreparedMessage>;
  /** Ticks or unticks a checklist item as the member, through the normal record update. */
  tick?(object: string, item: string, field: string, done: boolean, version: number): Promise<void>;
};

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isKey = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length <= 200;

/** A record's name as text: the engine answers a JSON value, which may be a number or null. */
function nameText(value: unknown): string {
  if (typeof value === 'string') return value;
  if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  return '';
}

function fieldFromApi(value: unknown): CardField | undefined {
  if (!isRecord(value) || !isKey(value.key) || typeof value.label !== 'string') return undefined;
  return {key: value.key, label: value.label, value: value.value ?? null};
}

function throughFromApi(value: unknown): CardThroughField[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap(field => isRecord(field) && isKey(field.key) && typeof field.label === 'string' && typeof field.type === 'string'
    ? [{key: field.key, label: field.label, type: field.type, value: field.value ?? null}]
    : []).slice(0, MAX_THROUGH_FIELDS);
}

function recordFromApi(value: unknown): CardRecord | undefined {
  if (!isRecord(value) || !isKey(value.id)) return undefined;
  const through = throughFromApi(value.through);
  const call = recordCallFromApi(value.call);
  const fields = Array.isArray(value.fields) ? value.fields.map(fieldFromApi).filter((field): field is CardField => field !== undefined).slice(0, MAX_CARD_FIELDS) : [];
  return {
    id: value.id,
    name: nameText(value.name),
    route: isLocalRoute(value.route) ? value.route : null,
    fields,
    ...(value.address !== undefined && value.address !== null ? {address: value.address} : {}),
    ...(Number.isSafeInteger(value.version) ? {version: value.version as number} : {}),
    ...(through.length ? {through} : {}),
    ...(call ? {call} : {}),
    ...(isRecord(value.map) ? {map: {starts: value.map.starts ?? null, ends: value.map.ends ?? null, status: value.map.status ?? null}} : {}),
  };
}

/** How a list's records are shown on a map; `undefined` when they are not, or the answer is not of the documented shape. */
function mapFromApi(value: unknown): CardMap | undefined {
  if (!isRecord(value) || !isKey(value.object) || !isKey(value.address) || !isKey(value.starts) || !isKey(value.status)) return undefined;
  return {object: value.object, address: value.address, starts: value.starts, status: value.status};
}

const isLabel = (value: unknown): value is string => typeof value === 'string' && value.trim().length > 0 && [...value].length <= 80;

/** The actions of a `next` card's answer of the documented shape; others are left out. */
function actionsFromApi(value: unknown): CardAction[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap(entry => {
    if (!isRecord(entry) || !isKey(entry.name) || !isLabel(entry.label)) return [];
    const fields = Array.isArray(entry.fields) ? entry.fields : [];
    const asked = fields.flatMap(field => isRecord(field) && isKey(field.key) && typeof field.label === 'string' && typeof field.type === 'string' ? [{key: field.key, label: field.label, type: field.type}] : []);
    if (asked.length !== fields.length) return [];
    // An action that confirms always asks for a second press, whatever it asks for.
    return [{name: entry.name, label: entry.label, fields: asked, ...(entry.confirm === true ? {confirm: true} : {}), ...(entry.message === true ? {message: true} : {})}];
  }).slice(0, MAX_CARD_ACTIONS);
}

/** The way to the record, or `undefined` when there is none or it is not of the documented shape. */
function journeyFromApi(value: unknown): CardJourney | undefined {
  if (!isRecord(value) || !isKey(value.object) || !isKey(value.action) || !isKey(value.address)) return undefined;
  const [undo] = actionsFromApi([value.undo]);
  return {object: value.object, action: value.action, address: value.address, ...(value.to === undefined || value.to === null ? {} : {to: value.to}), message: value.message === true, ...(undo ? {undo} : {})};
}

function checklistFromApi(value: unknown): CardChecklist | undefined {
  if (!isRecord(value) || !isKey(value.object) || !isKey(value.done) || !Array.isArray(value.items)) return undefined;
  const items = value.items.flatMap(item => isRecord(item) && isKey(item.id) && typeof item.done === 'boolean' && Number.isSafeInteger(item.version)
    ? [{id: item.id, name: nameText(item.name), done: item.done, required: item.required === true, version: item.version as number, editable: item.editable === true}]
    : []);
  return {object: value.object, done: value.done, items: items.slice(0, MAX_CHECKLIST_ITEMS)};
}

/** A count card's comparison, or `undefined` when there is none or it is not of the documented shape: the count is still shown. */
function compareFromApi(value: unknown): CardCompare | undefined {
  if (!isRecord(value) || typeof value.label !== 'string' || typeof value.count !== 'number' || !Number.isFinite(value.count)) return undefined;
  const label = value.label.trim();
  if (!label || [...label].length > MAX_COMPARE_LABEL || /\p{Cc}/u.test(label)) return undefined;
  return {label, count: value.count};
}

function reportFromApi(value: unknown): CardReport | undefined {
  if (!isRecord(value) || !isKey(value.id) || typeof value.name !== 'string') return undefined;
  const chart = reportCharts.find(known => known.value === value.chart)?.value ?? 'table';
  return {
    id: value.id,
    name: value.name,
    chart,
    labelColumn: isKey(value.label_column) ? value.label_column : null,
    valueColumn: isKey(value.value_column) ? value.value_column : null,
  };
}

/**
 * A card's answer, checked against the presentation the app offered it as.
 * Anything of another shape is {@link DashboardCardsError} `invalid`; extra
 * records, fields and rows beyond the documented limits are cut.
 */
export function cardBodyFromApi(body: unknown, presentation: AppCardPresentation): CardBody {
  const invalid = () => new DashboardCardsError('invalid');
  if (!isRecord(body)) throw invalid();
  if (body.presentation !== undefined && body.presentation !== presentation) throw invalid();
  switch (presentation) {
    case 'list': {
      if (!Array.isArray(body.records)) throw invalid();
      const records = body.records.map(recordFromApi);
      if (records.some(record => record === undefined)) throw invalid();
      const map = mapFromApi(body.map);
      return {presentation, records: (records as CardRecord[]).slice(0, MAX_CARD_RECORDS), ...(map ? {map} : {})};
    }
    case 'count': {
      if (typeof body.count !== 'number' || !Number.isFinite(body.count)) throw invalid();
      const compare = compareFromApi(body.compare);
      return compare ? {presentation, count: body.count, compare} : {presentation, count: body.count};
    }
    case 'next': {
      if (body.record === null) return {presentation, record: null};
      const record = recordFromApi(body.record);
      if (!record) throw invalid();
      // Actions need the version they are run at; without it none is offered.
      const actions = record.version === undefined ? [] : actionsFromApi(body.actions);
      const checklist = checklistFromApi(body.checklist);
      const journey = record.version === undefined ? undefined : journeyFromApi(body.journey);
      return {presentation, record, ...(actions.length ? {actions} : {}), ...(checklist ? {checklist} : {}), ...(journey ? {journey} : {})};
    }
    case 'report': {
      const report = reportFromApi(body.report);
      if (!report || !Array.isArray(body.columns) || !Array.isArray(body.rows)) throw invalid();
      const columns = body.columns.filter((column): column is QueryColumn => isRecord(column) && isKey(column.key) && typeof column.type === 'string').map(column => ({key: column.key, type: column.type}));
      const rows = body.rows.filter(isRecord).slice(0, MAX_REPORT_CARD_ROWS);
      return {presentation, report, columns, rows};
    }
  }
}

/** How long a write, or a message being prepared, may go without an answer before the card stops waiting. */
export const WRITE_MS = 30_000;

/** The card endpoint over HTTP: the server's, or the device bridge's, which answers the same paths. */
export function createDashboardCardsApiClient(workspaceId: string, fetcher: typeof fetch = languageFetch): DashboardCardsClient {
  const base = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/dashboard-cards`;
  const records = (object: string) => `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/objects/${encodeURIComponent(object)}/records`;
  /** A record write; refusals are the objects API's errors, with their codes and issues. */
  async function write(url: string, method: 'POST' | 'PATCH', json: Record<string, unknown>): Promise<void> {
    // Without an answer it may still have been saved: sent again at the same version, it is then a conflict.
    const {response, body} = await answered(url, {method, headers: {accept: 'application/json', 'content-type': 'application/json'}, body: JSON.stringify(json)});
    if (!response.ok) throw problemError(response.status, body);
    // A success that is not the record is no answer of the engine's: a network's own page, say.
    if (!isRecord(body) || typeof body.id !== 'string') throw new ObjectsApiError('unavailable');
  }
  /** A request's whole answer, or `unavailable` when there is none in time; a body that is not JSON reads as empty. */
  async function answered(url: string, init: RequestInit): Promise<{response: Response; body: unknown}> {
    try {
      return await within(WRITE_MS, undefined, async signal => {
        const response = await fetcher(url, {...init, credentials: 'same-origin', cache: 'no-store', signal});
        return {response, body: await response.json().catch(() => ({})) as unknown};
      });
    } catch {
      throw new ObjectsApiError('unavailable');
    }
  }
  return {
    runAction: (object, record, action, version, values) => write(`${records(object)}/${encodeURIComponent(record)}/quick-actions/${encodeURIComponent(action)}`, 'POST', {expected_version: version, values}),
    async prepareMessage(object, record, action, locale) {
      const {response, body} = await answered(`${records(object)}/${encodeURIComponent(record)}/quick-actions/${encodeURIComponent(action)}/message?locale=${encodeURIComponent(locale)}`, {headers: {accept: 'application/json'}});
      if (!response.ok) throw problemError(response.status, body);
      return preparedMessageFromApi(body);
    },
    tick: (object, item, field, done, version) => write(`${records(object)}/${encodeURIComponent(item)}`, 'PATCH', {[field]: done, expected_version: version}),
    async card(id, presentation, signal) {
      let response: Response;
      try {
        response = await fetcher(`${base}/${encodeURIComponent(id)}`, {headers: {accept: 'application/json'}, credentials: 'same-origin', cache: 'no-store', signal});
      } catch (error) {
        if (signal?.aborted) throw error;
        throw new DashboardCardsError('unavailable');
      }
      if (response.status === 404) throw new DashboardCardsError('missing');
      if (response.status >= 500 || response.status === 408 || response.status === 429) throw new DashboardCardsError('unavailable');
      if (!response.ok) {
        const code: unknown = await response.json().then((problem: {code?: unknown} | null) => problem?.code, () => undefined);
        throw new DashboardCardsError(response.status === 409 && code === 'storage.workspace_locked' ? 'locked' : 'refused');
      }
      let body: unknown;
      try {
        body = await response.json();
      } catch {
        throw new DashboardCardsError('invalid');
      }
      return cardBodyFromApi(body, presentation);
    },
  };
}

export function resolveDashboardCardsClient(workspaceId: string): DashboardCardsClient {
  return createDashboardCardsApiClient(workspaceId);
}

/**
 * Why adding or removing a workspace card failed: `exists` is a report
 * already on the app, `limit` an app holding the most it may, `private` a
 * report not shared with the workspace, `missing` an app or report that is
 * not there or that the member does not see, `denied` a member without
 * `reports.manage`, and `unavailable` anything else.
 */
export type WorkspaceCardFailure = 'exists' | 'limit' | 'private' | 'missing' | 'denied' | 'unavailable';

export class WorkspaceCardError extends Error {
  constructor(readonly reason: WorkspaceCardFailure) {
    super(`The workspace card could not be changed (${reason}).`);
  }
}

/** Adds and removes the saved reports the workspace shows on an app's Today (ADR 0041 §5). */
export type WorkspaceCardsClient = {
  add(appId: string, reportId: string): Promise<void>;
  remove(appId: string, reportId: string): Promise<void>;
};

async function workspaceCardFailure(response: Response): Promise<WorkspaceCardError> {
  let body: unknown;
  try { body = await response.json(); } catch { /* no problem body */ }
  const code = isRecord(body) && typeof body.code === 'string' ? body.code : '';
  const issues = isRecord(body) && Array.isArray(body.errors) ? body.errors : [];
  if (response.status === 404) return new WorkspaceCardError('missing');
  if (response.status === 403) return new WorkspaceCardError('denied');
  if (response.status === 409 && code === 'apps.card_exists') return new WorkspaceCardError('exists');
  if (response.status === 409 && code === 'apps.cards_limit_reached') return new WorkspaceCardError('limit');
  if (response.status === 400 && issues.some(issue => isRecord(issue) && issue.code === 'apps.card_report_private')) return new WorkspaceCardError('private');
  return new WorkspaceCardError('unavailable');
}

/** The server's workspace card routes; a device serves none, so the shell offers this only on the server. */
export function createWorkspaceCardsApiClient(workspaceId: string, fetcher: typeof fetch = languageFetch): WorkspaceCardsClient {
  const cards = (appId: string) => `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/apps/${encodeURIComponent(appId)}/cards`;
  async function send(url: string, init: RequestInit): Promise<void> {
    let response: Response;
    try {
      response = await fetcher(url, {...init, credentials: 'same-origin', cache: 'no-store'});
    } catch {
      throw new WorkspaceCardError('unavailable');
    }
    if (!response.ok) throw await workspaceCardFailure(response);
  }
  return {
    add: (appId, reportId) => send(cards(appId), {method: 'POST', headers: {accept: 'application/json', 'content-type': 'application/json'}, body: JSON.stringify({report_id: reportId})}),
    remove: (appId, reportId) => send(`${cards(appId)}/${encodeURIComponent(reportId)}`, {method: 'DELETE', headers: {accept: 'application/json'}}),
  };
}
