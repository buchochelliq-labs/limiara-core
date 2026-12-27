/**
 * Record drafts (ADR 0036): a member's unfinished input to a record form,
 * kept on this device until they save it, discard it, sign out or it
 * expires. A draft is never a record change and holds no authority: saving
 * one is the ordinary create or update, with every server check.
 */

/** What a form input holds: text, a checkbox, or a multi-select's values. Same as the record form's. */
export type DraftInput = string | boolean | string[];

/** The `drafts` block of the host's UI contributions (ADR 0036 §3). A host that sends none keeps no drafts. */
export type DraftsContribution = {
  /** `browser`: IndexedDB, encrypted with a server-held key. `host`: the device bridge's routes, in the replica (ADR 0036 §10). */
  store: 'browser' | 'host';
  expiryDays: number;
  maxDrafts: number;
  maxBytes: number;
};

/** Reads the contribution block, refusing anything malformed so a bad host means no drafts rather than wrong ones. */
export function draftsContributionFromApi(value: unknown): DraftsContribution | null {
  if (!value || typeof value !== 'object') return null;
  const block = value as Record<string, unknown>;
  const store = block.store;
  const expiryDays = block.expiry_days;
  const maxDrafts = block.max_drafts;
  const maxBytes = block.max_bytes;
  if (store !== 'browser' && store !== 'host') return null;
  if (!Number.isInteger(expiryDays) || (expiryDays as number) < 1 || (expiryDays as number) > 90) return null;
  if (!Number.isInteger(maxDrafts) || (maxDrafts as number) < 1) return null;
  if (!Number.isInteger(maxBytes) || (maxBytes as number) < 1) return null;
  return {store, expiryDays: expiryDays as number, maxDrafts: maxDrafts as number, maxBytes: maxBytes as number};
}

/** `kept`: a record's unsent edits the device kept when the member lost the record (ADR 0041 §8); only the device writes these. */
export type DraftKind = 'edit' | 'action' | 'create' | 'kept';

/** The parent a new record starts under, such as New on a related list. Ids only; the parent's name is in the encrypted document. */
export type DraftParent = {object: string; id: string; field: string};

/**
 * Which form a draft belongs to (ADR 0036 §2). Edits have one draft per
 * record (and per update action); each new-record form has its own.
 */
export type DraftKey =
  | {kind: 'edit'; object: string; record: string}
  | {kind: 'action'; object: string; record: string; action: string}
  /** `guided`: the guided create the draft belongs to (ADR 0046 §1), whose wizard continues it. */
  | {kind: 'create'; object: string; draft: string; parent?: DraftParent; action?: string; guided?: string}
  /** Unsent edits to a record the member no longer has; it can only be read or discarded. */
  | {kind: 'kept'; object: string; record: string};

/** One changed field: where the member started and what they typed. */
export type DraftField = {
  start: DraftInput;
  value: DraftInput;
  /** The field's type when drafted, so a changed type is noticed on restore. */
  type: string;
  /** For a lookup: the name the picker showed for the chosen record. */
  label?: string;
  /** For a related-to field: the chosen record's object. */
  object?: string;
};

/** The encrypted payload: everything that names or holds record data. */
export type DraftDocument = {
  format: 1;
  key: DraftKey;
  object: string;
  /** The object's label when drafted, for the Drafts list of a new record. */
  objectLabel: string;
  /** An edit's or action's record when the form opened. */
  record?: {id: string; version: number; name: string};
  /** A new record's parent name, as the form showed it. */
  parentName?: string;
  action?: {name: string; label: string};
  /** Only the fields the member changed, keyed by API name; the record name is `name`. */
  fields: Record<string, DraftField>;
  /** A guided create's answers besides the record's own fields (ADR 0046 §1). */
  guided?: GuidedDraft;
  /** A `kept` draft's edits: only what the member typed, never the record's other values. */
  kept?: KeptEdits;
  startedAt: number;
  changedAt: number;
};

/** One field the member changed on a record they no longer have: its label when kept (`null` for the name and notes), its type and the value they typed, as the record API writes values. */
export type KeptValue = {label: string | null; type: string; value: unknown; options?: Record<string, string>};

/**
 * Why a record's unsent edits were kept, and what they were: the record
 * left the device (`access_lost`), or the member may no longer change
 * those fields (`not_writable`, ADR 0024 §3), where the record is still
 * theirs to read and shows the office's values.
 */
export type KeptEdits = {reason: 'access_lost' | 'not_writable'; values: Record<string, KeptValue>; /** The device's own mark that the member has not yet seen the notice of a hand-back; nothing here reads it. */ counted?: boolean};

/** What one step of a guided create was answered with, as typed. Values are re-checked on restore. */
export type GuidedDraftStep =
  /** A record the member picked; it is read again on restore. */
  | {mode: 'pick'; record: {object: string; id: string; name: string}}
  /** A create option, with what was typed for each record it makes, by record name and field. */
  | {mode: 'create'; option: string; records: Record<string, Record<string, DraftInput>>}
  /** A new place or optional record, by field. */
  | {mode: 'new'; values: Record<string, DraftInput>};

/** A guided create in progress (ADR 0046 §1): where the member was, and each step's answer. */
export type GuidedDraft = {
  /** The guided create's id, `<plugin>:<name>`. */
  id: string;
  /** The step the member was on. */
  step: string;
  steps: Record<string, GuidedDraftStep>;
  /** Names the pickers showed for chosen records, by the wizard's field keys. */
  names: Record<string, string>;
  /** Address fields whose country the member chose, by the wizard's field keys. */
  countries: string[];
  /** What the address finder knows of the second line of an address (`AreaLine`), by step and field key; absent in older drafts. */
  areas?: Record<string, {area: string; place: string; emptied: string}>;
};

/** What stays plain beside the payload, so expiry and clearing work without the key. */
export type DraftMeta = {
  id: string;
  format: 1;
  member: string;
  workspace: string;
  key: string;
  kind: DraftKind;
  object: string;
  changedAt: number;
  expiresAt: number;
  size: number;
  revision: number;
  writer: string;
};

export type StoredDraft = {meta: DraftMeta; document: DraftDocument};

/** Why a draft could not be written; each has its own message (ADR 0036 §7). */
export type DraftRefusal = 'limit' | 'too_large' | 'quota' | 'other_tab' | 'failed';

export type PutResult = {ok: true; meta: DraftMeta} | {ok: false; reason: DraftRefusal};

/**
 * Counts of drafts that expired or could not be restored since the member
 * last looked, and, on a device, records whose unsent edits were kept and
 * the member's unsent changes that went with a field that left the device
 * (`changes`, ADR 0036 §5.5): a count only, shown as one sentence; and
 * records whose unsent changes were handed back because the member may no
 * longer change those fields (`returned`, ADR 0024 §3); and records the
 * member restored here that left the device before the restore was sent
 * (`unrestored`, ADR 0056 §5).
 */
export type DraftNotices = {expired: number; dropped: number; kept?: number; changes?: number; returned?: number; unrestored?: number};

export type NoticeKind = 'expired' | 'dropped' | 'kept' | 'changes' | 'returned' | 'unrestored';

/**
 * The one interface the shell writes drafts through (ADR 0036 §3). A store
 * is bound to one member and one workspace; the browser implementation
 * encrypts, the device implementation calls the bridge.
 */
export interface DraftStore {
  /** Every readable draft of this member and workspace, newest first. Unreadable ones are deleted and counted as dropped. */
  list(): Promise<StoredDraft[]>;
  get(id: string): Promise<StoredDraft | null>;
  /**
   * Writes the whole draft in one atomic step, if it is still at
   * `expectedRevision` (0 for a new draft), so one tab never overwrites
   * another's newer write.
   */
  put(id: string, document: DraftDocument, expectedRevision: number): Promise<PutResult>;
  delete(id: string): Promise<void>;
  /** Deletes every draft of this member and workspace. */
  clear(): Promise<void>;
  /** Deletes drafts older than the expiry, counting them for the next notice. */
  sweep(expiryDays: number): Promise<number>;
  /**
   * Reads the notice counts named in `only` (all of them when left out)
   * and resets just those, once read: a form's prompt shows expired and
   * dropped drafts, and leaves kept ones for the Drafts page, which shows
   * them.
   */
  takeNotices(only?: readonly NoticeKind[]): Promise<DraftNotices>;
}

const dayMs = 86_400_000;

export const expiresAt = (changedAt: number, expiryDays: number) => changedAt + expiryDays * dayMs;

/** Whether a draft expires within a day, for "Expires tomorrow". */
export const expiresSoon = (changedAt: number, expiryDays: number, now = Date.now()) => expiresAt(changedAt, expiryDays) - now <= dayMs;

/** The plain index key of a draft key; record ids and API names only. */
export function serialiseKey(key: DraftKey): string {
  switch (key.kind) {
    case 'edit': return JSON.stringify(['edit', key.object, key.record]);
    case 'kept': return JSON.stringify(['kept', key.object, key.record]);
    case 'action': return JSON.stringify(['action', key.object, key.record, key.action]);
    case 'create': {
      const parts = ['create', key.object, key.draft, key.parent?.object ?? null, key.parent?.id ?? null, key.parent?.field ?? null, key.action ?? null];
      // Only a guided draft has the eighth part, so every other key reads as it always has.
      return JSON.stringify(key.guided ? [...parts, key.guided] : parts);
    }
  }
}
