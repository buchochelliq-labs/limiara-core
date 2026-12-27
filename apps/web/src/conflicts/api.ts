/**
 * Sync conflicts waiting for the member (ADR 0036 slice 2, ADR 0041 §8).
 * Only a device replica holds them: its contributions say
 * `sync_conflicts`, and its bridge answers `/sync/conflicts`. The server
 * answers no such route, so the shell asks only where the host offers it.
 *
 * Everything here is inert data. Values are kept as the host sent them and
 * rendered as text; a field or entry of an unexpected shape is dropped.
 */

import {languageFetch} from '../i18n/request';
import {draftIdPattern} from '../drafts/model';

export type ConflictSide = 'mine' | 'office';

export type ConflictField = {
  field: string;
  /** The field's label, or `null` for the record's name, notes and owner. */
  label: string | null;
  type: string | null;
  editable: boolean;
  /** Where both started, the office's value and the member's. */
  start: unknown;
  office: unknown;
  mine: unknown;
};

export type DeletionConflict = 'deleted_here' | 'deleted_on_server';

export type AvailableConflict = {
  available: true;
  object: string;
  recordId: string;
  heldAt: string;
  objectLabel: string;
  nameLabel: string;
  name: string;
  officeUpdatedAt: string;
  officeUpdatedBy: string | null;
  deletion: DeletionConflict | null;
  fields: ConflictField[];
  /** The member's changes to fields they may no longer read: dropped, counted, never named. */
  hidden: number;
};

/**
 * A record no longer available to the member: nothing of it is shown, and the member's changes to it were not sent.
 * `keptDraft` names the draft that keeps those changes, when the host kept one (ADR 0036 §10), and only then.
 */
export type UnavailableConflict = {available: false; object: string; recordId: string; heldAt: string; keptDraft?: string};

export type HeldConflict = AvailableConflict | UnavailableConflict;

export type ConflictList = {conflicts: HeldConflict[]; names: Record<string, string>};

export type SettleChoice =
  | {choice: 'mine' | 'office'; keepDeletion?: boolean}
  | {choice: 'fields'; fields: Record<string, ConflictSide>; keepDeletion?: boolean};

/** What a settle did not keep: changes the member may no longer make, by field, and how many to fields they may no longer read. */
export type SettleResult = {dropped: Array<{field: string; label: string | null}>; hidden: number};

/** Why the record's rules refused the member's values: by field API name, with the rule's message. */
export type ConflictIssue = {field: string; detail: string};

export type ConflictsErrorKind = 'denied' | 'locked' | 'unavailable' | 'invalid' | 'rejected' | 'gone' | 'failed';

export class ConflictsError extends Error {
  constructor(readonly kind: ConflictsErrorKind, readonly code?: string, readonly issues: ConflictIssue[] = []) {
    super(code ?? kind);
  }
}

export interface ConflictsClient {
  list(signal?: AbortSignal): Promise<ConflictList>;
  settle(object: string, recordId: string, choice: SettleChoice): Promise<SettleResult>;
  dismiss(object: string, recordId: string): Promise<void>;
}

const MAX_TEXT = 2000;
const isText = (value: unknown, max = MAX_TEXT): value is string => typeof value === 'string' && value.length > 0 && value.length <= max;
const objectName = /^[a-z][a-z0-9_.-]*:[a-z][a-z0-9_]*$/;
const recordId = /^[A-Za-z0-9]{1,64}$/;
const deletions: readonly DeletionConflict[] = ['deleted_here', 'deleted_on_server'];

function fieldFromApi(value: unknown): ConflictField | undefined {
  if (typeof value !== 'object' || value === null) return undefined;
  const field = value as Record<string, unknown>;
  if (!isText(field.field, 300)) return undefined;
  return {
    field: field.field,
    label: isText(field.label, 300) ? field.label : null,
    type: isText(field.type, 40) ? field.type : null,
    editable: field.editable === true,
    start: field.start ?? null,
    office: field.office ?? null,
    mine: field.mine ?? null,
  };
}

/** The host's list as inert data. */
export function conflictsFromApi(value: unknown): ConflictList {
  const body = typeof value === 'object' && value !== null ? value as Record<string, unknown> : {};
  const names: Record<string, string> = {};
  if (typeof body.names === 'object' && body.names !== null) {
    for (const [id, name] of Object.entries(body.names as Record<string, unknown>)) if (isText(name, 300)) names[id] = name;
  }
  const conflicts: HeldConflict[] = [];
  for (const entry of Array.isArray(body.data) ? body.data : []) {
    if (typeof entry !== 'object' || entry === null) continue;
    const item = entry as Record<string, unknown>;
    if (!isText(item.object, 300) || !objectName.test(item.object) || !isText(item.record_id, 64) || !recordId.test(item.record_id)) continue;
    const heldAt = isText(item.held_at, 64) ? item.held_at : '';
    if (item.available !== true) {
      const keptDraft = typeof item.kept_draft === 'string' && draftIdPattern.test(item.kept_draft) ? item.kept_draft : undefined;
      conflicts.push({available: false, object: item.object, recordId: item.record_id, heldAt, ...(keptDraft ? {keptDraft} : {})});
      continue;
    }
    const office = typeof item.office === 'object' && item.office !== null ? item.office as Record<string, unknown> : {};
    const fields = Array.isArray(item.fields) ? item.fields.map(fieldFromApi).filter((field): field is ConflictField => field !== undefined) : [];
    conflicts.push({
      available: true,
      object: item.object,
      recordId: item.record_id,
      heldAt,
      objectLabel: isText(item.object_label, 300) ? item.object_label : item.object,
      nameLabel: isText(item.name_label, 300) ? item.name_label : '',
      name: typeof item.name === 'string' ? item.name.slice(0, MAX_TEXT) : '',
      officeUpdatedAt: isText(office.updated_at, 64) ? office.updated_at : '',
      officeUpdatedBy: isText(office.updated_by, 64) ? office.updated_by : null,
      deletion: deletions.find(known => known === item.deletion) ?? null,
      fields,
      hidden: typeof item.hidden === 'number' && Number.isInteger(item.hidden) && item.hidden > 0 ? Math.min(item.hidden, 1000) : 0,
    });
  }
  return {conflicts, names};
}

function issuesFrom(value: unknown): ConflictIssue[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap(item => {
    if (typeof item !== 'object' || item === null) return [];
    const issue = item as Record<string, unknown>;
    return isText(issue.field, 300) ? [{field: issue.field, detail: isText(issue.detail, 500) ? issue.detail : ''}] : [];
  }).slice(0, 50);
}

/** The settle's answer as inert data. */
export function settleResultFromApi(value: unknown): SettleResult {
  const body = typeof value === 'object' && value !== null ? value as Record<string, unknown> : {};
  const dropped = Array.isArray(body.dropped) ? body.dropped.flatMap(item => {
    if (typeof item !== 'object' || item === null) return [];
    const change = item as Record<string, unknown>;
    return isText(change.field, 300) ? [{field: change.field, label: isText(change.label, 300) ? change.label : null}] : [];
  }).slice(0, 200) : [];
  const hidden = typeof body.hidden === 'number' && Number.isInteger(body.hidden) && body.hidden > 0 ? Math.min(body.hidden, 1000) : 0;
  return {dropped, hidden};
}

async function failure(response: Response): Promise<ConflictsError> {
  const problem = await response.json().catch(() => ({})) as {code?: unknown; errors?: unknown};
  const code = typeof problem.code === 'string' ? problem.code : undefined;
  if (code === 'sync.lease_expired') return new ConflictsError('locked', code);
  if (code === 'sync.conflict_unavailable') return new ConflictsError('unavailable', code);
  // The record's rules, or the member's field access, refused their values.
  if (code === 'validation.failed' || (response.status === 403 && issuesFrom(problem.errors).length > 0)) return new ConflictsError('rejected', code, issuesFrom(problem.errors));
  if (response.status === 403) return new ConflictsError('denied', code);
  if (response.status === 400) return new ConflictsError('invalid', code);
  if (response.status === 404) return new ConflictsError('gone', code);
  return new ConflictsError('failed', code);
}

export function createConflictsApiClient(workspaceId: string, fetcher: typeof fetch = languageFetch): ConflictsClient {
  const base = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/sync/conflicts`;
  const one = (object: string, id: string) => `${base}/${encodeURIComponent(object)}/${encodeURIComponent(id)}`;
  return {
    async list(signal) {
      const response = await fetcher(base, {headers: {accept: 'application/json'}, cache: 'no-store', signal});
      if (!response.ok) throw await failure(response);
      return conflictsFromApi(await response.json());
    },
    async settle(object, id, choice) {
      const deletion = choice.keepDeletion === undefined ? {} : {keep_deletion: choice.keepDeletion};
      const body = choice.choice === 'fields' ? {choice: 'fields', fields: choice.fields, ...deletion} : {choice: choice.choice, ...deletion};
      const response = await fetcher(`${one(object, id)}/settle`, {method: 'POST', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify(body)});
      if (!response.ok) throw await failure(response);
      return settleResultFromApi(await response.json().catch(() => ({})));
    },
    async dismiss(object, id) {
      const response = await fetcher(one(object, id), {method: 'DELETE', headers: {accept: 'application/json'}});
      if (!response.ok) throw await failure(response);
    },
  };
}
