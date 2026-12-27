import {languageFetch} from '../i18n/request';
import {activeText} from '../i18n/LanguageProvider';
import {formatLocale} from '../i18n/format';
// Workspace objects (ADR 0015): objects and fields administrators define at
// runtime and the records members keep in them. Served by the kernel object
// engine, never by a feature plugin. Every value from the API is data and is
// rendered as text.

import {addressText} from './address';
import {binPageFromApi, binParams, binTypesFromApi, type BinPage, type BinQuery, type BinRow, type BinType} from './bin';
import {binBatchFromApi, binDeletionFromApi, binPreviewFromApi, binToEmptyFromApi, type BinBatch, type BinChoice, type BinDeletion, type BinFate, type BinPreview, type BinToEmpty, type EmptyRequest} from './binRemoval';
import type {CompositeCreate} from './guided';

export type FieldType =
  | 'text' | 'long_text' | 'email' | 'phone' | 'url' | 'number' | 'currency' | 'percent'
  | 'boolean' | 'date' | 'date_time' | 'picklist' | 'multi_picklist' | 'lookup' | 'formula'
  | 'master_detail' | 'rollup' | 'related_to' | 'text_list' | 'address'
  // Files (ADR 0055): shown in sections of their own, in a development build.
  | 'photos' | 'signature';

export const fieldTypes: readonly {value: FieldType; label: string}[] = [
  {value: 'text', label: 'Text'},
  {value: 'long_text', label: 'Long text'},
  {value: 'email', label: 'Email'},
  {value: 'phone', label: 'Phone'},
  {value: 'url', label: 'URL'},
  {value: 'number', label: 'Number'},
  {value: 'currency', label: 'Currency'},
  {value: 'percent', label: 'Percent'},
  {value: 'boolean', label: 'Checkbox'},
  {value: 'date', label: 'Date'},
  {value: 'date_time', label: 'Date and time'},
  {value: 'picklist', label: 'Picklist'},
  {value: 'multi_picklist', label: 'Multi-select picklist'},
  {value: 'text_list', label: 'Text list (tags)'},
  {value: 'address', label: 'Address'},
  {value: 'lookup', label: 'Lookup'},
  {value: 'master_detail', label: 'Master-detail'},
  {value: 'related_to', label: 'Related to'},
  {value: 'formula', label: 'Formula'},
  {value: 'rollup', label: 'Roll-up summary'},
];

/** How a roll-up summary field summarises its detail records (ADR 0026). */
export type RollupFunction = 'count' | 'sum' | 'min' | 'max';

export const rollupFunctions: readonly {value: RollupFunction; label: string}[] = [
  {value: 'count', label: 'Count'},
  {value: 'sum', label: 'Sum'},
  {value: 'min', label: 'Minimum'},
  {value: 'max', label: 'Maximum'},
];

/** The detail records a roll-up summary reads, by API names. */
export type FieldRollup = {function: RollupFunction; object: string; relationship: string; field: string | null};

/** Whether a field points to another record: a lookup or a master-detail field. */
export function isReference(type: FieldType): boolean {
  return type === 'lookup' || type === 'master_detail';
}

/** Whether a field's value is a record id: a lookup, master-detail or related-to field (ADR 0033). */
export function holdsReference(type: FieldType): boolean {
  return isReference(type) || type === 'related_to';
}

/** The objects a reference field may point at: its allowlist, or its one target. */
export function referenceTargets(field: ObjectField): string[] {
  if (field.type === 'related_to') return field.referenceObjects ?? [];
  return isReference(field.type) && field.referenceObject ? [field.referenceObject] : [];
}

/** The most objects a related-to field may allow (ADR 0033). */
export const referenceObjectsMax = 10;

/** Whether a picklist value closes the record, and how (ADR 0037 §1). */
export type OptionOutcome = 'open' | 'positive' | 'negative';
export type PicklistOption = {value: string; label: string; active: boolean; default: boolean; outcome?: OptionOutcome; weight?: number | null};

/** An option's outcome, `open` when the server sent none. */
export function optionOutcome(option: PicklistOption): OptionOutcome {
  return option.outcome === 'positive' || option.outcome === 'negative' ? option.outcome : 'open';
}

export type ObjectField = {
  /** For formula fields (ADR 0021): the formula and the type it gives. */
  formula?: string | null;
  formulaType?: FieldType | null;
  /** For roll-up summary fields (ADR 0026): what they summarise. */
  rollup?: FieldRollup | null;
  apiName: string;
  label: string;
  description: string | null;
  type: FieldType;
  origin: 'system' | 'plugin' | 'workspace';
  required: boolean;
  unique: boolean;
  indexed: boolean;
  options: PicklistOption[];
  referenceObject: string | null;
  /** For related-to fields (ADR 0033): the objects a value may point at, in order. */
  referenceObjects?: string[] | null;
  deleteBehaviour: 'clear' | 'restrict' | null;
  /** A lookup to its own object that forms a hierarchy: no cycles, at most ten levels (ADR 0045 E3). */
  hierarchy?: boolean;
  /** Forms and record pages show the field only for these values of a picklist of the same object (ADR 0045 E5). */
  shownFor?: ShownFor | null;
  /** A query condition new lookup values must meet (ADR 0028). */
  lookupFilter?: string | null;
  trackHistory: boolean;
  /** Field-level permissions (G5): the permission ids a member needs to read and to change the field's values. */
  readPermission?: string | null;
  writePermission?: string | null;
  /** What the signed-in member may do with the field; both true when the server does not say. */
  access?: FieldAccess;
  version: number;
};

/** What the signed-in member may do with one field (G5). */
export type FieldAccess = {read: boolean; edit: boolean};

/** A permission a field may name, from the workspace's catalog. */
export type FieldPermissionChoice = {id: string; description: string};

/** Whether the member may see a field's values; hidden fields are left out of records, lists and forms. */
export function canReadField(field: ObjectField): boolean {
  return field.access?.read !== false;
}

/** Whether the member may change a field; others are shown read-only. */
export function canEditField(field: ObjectField): boolean {
  return canReadField(field) && field.access?.edit !== false;
}

/** The fields the member may read, in order. */
/** A picklist of the same object and the values for which a field shows (ADR 0045 E5). */
export type ShownFor = {field: string; values: string[]};

/**
 * Whether forms and record pages show `field` for a record whose values `valueOf` reads (ADR 0045 E5).
 * Presentation only, never access: when the member cannot read the picklist the field shows,
 * and the server decides what is required from the stored value.
 */
export function isShown(object: ObjectDescription, field: ObjectField, valueOf: (apiName: string) => unknown): boolean {
  const rule = field.shownFor;
  if (!rule) return true;
  const picklist = object.fields.find(item => item.apiName === rule.field);
  if (!picklist || !canReadField(picklist)) return true;
  const value = valueOf(rule.field);
  return typeof value === 'string' && rule.values.includes(value);
}

export function readableFields(fields: readonly ObjectField[]): ObjectField[] {
  return fields.filter(canReadField);
}

/**
 * Whether the member may give `apiName` a value on `form` (G5): the name, or
 * a field the member may change. A field the description leaves out is one
 * the member cannot read, so it cannot be set either.
 */
export function canSetField(form: Pick<ObjectDescription, 'fields'>, apiName: string): boolean {
  if (apiName === 'name') return true;
  const field = form.fields.find(item => item.apiName === apiName);
  return field !== undefined && canEditField(field);
}

/**
 * Whether the member can complete a quick action (ADR 0032) on its form
 * object (the record's object for an update action, the child for a create
 * action): every value it sets without asking, its presets and a create
 * action's reference to the record, is one the member may change. The
 * server leaves other actions out of members' lists; administrators list
 * every action, so pages check too.
 */
/**
 * Whether an update action is offered on a record: one with `offeredWhen`
 * only while its picklist holds one of the values. The server checks it
 * again when the action runs.
 */
export function offeredOn(action: Pick<QuickAction, 'kind' | 'offeredWhen'>, record: Pick<ObjectRecord, 'values'>): boolean {
  const when = action.offeredWhen;
  if (action.kind !== 'update' || !when) return true;
  const value = record.values[when.field];
  return typeof value === 'string' && when.values.includes(value);
}

/**
 * Whether an update action runs through its own route rather than an
 * ordinary save: one offered only from some statuses, which the server
 * checks, and one that asks for nothing.
 */
export function runsAsAction(action: Pick<QuickAction, 'kind' | 'offeredWhen' | 'fields'>): boolean {
  return action.kind === 'update' && (Boolean(action.offeredWhen) || action.fields.length === 0);
}

export function canCompleteAction(action: Pick<QuickAction, 'presets' | 'targetField'>, form: Pick<ObjectDescription, 'fields'>): boolean {
  return [...Object.keys(action.presets), ...(action.targetField ? [action.targetField] : [])].every(apiName => canSetField(form, apiName));
}

/** A record in a related list or a lookup picker (ADR 0028). */
export type RecordLink = {id: string; name: string};
/** The records of another object that point at a record through one field. */
export type RelatedList = {object: string; objectLabel: string; objectPluralLabel: string; field: string; fieldLabel: string; masterDetail: boolean; records: RecordLink[]; nextCursor: string | null};

/** One record on a record's Activity timeline (ADR 0033 §4). Every value is data from the API, shown as text. */
export type TimelineItem = {object: string; objectLabel: string; id: string; name: string; date: string | null; dateField: string; dateType: 'date' | 'date_time'; createdAt: string | null; open: boolean; through: string; details: {field: string; label: string; value: string}[]};
/**
 * A record's Activity timeline: `sources` counts the timeline sources that
 * can point at it (none: no Activity section), `open` comes with the first
 * page, `past` pages with `nextCursor`, and `actions` names the record's
 * create quick actions that make timeline records.
 */
export type Timeline = {sources: number; open: TimelineItem[]; openMore: boolean; past: TimelineItem[]; nextCursor: string | null; actions: string[]};
/** How a fixture object appears on timelines, as a plugin declares it in `[objects.timeline]`. */
export type FixtureTimelineSource = {through: string[]; date: string; open?: {field: string; equals: string} | 'upcoming'};

export type ObjectAccess = {read: boolean; create: boolean; edit: boolean; delete: boolean; view_all: boolean; modify_all: boolean; /** Customising the object's fields, rules, quick actions and automations (ADR 0035 G10). */ customise?: boolean};

export const noAccess: ObjectAccess = {read: false, create: false, edit: false, delete: false, view_all: false, modify_all: false};

/** Who sees an object's records by default (ADR 0016). */
export type SharingModel = 'private' | 'read' | 'read_write';

export const sharingModels: readonly {value: SharingModel; label: string; description: string}[] = [
  {value: 'read_write', label: 'Public read/write', description: 'Everyone with access to the object can see and edit every record.'},
  {value: 'read', label: 'Public read only', description: 'Everyone can see every record; only owners, their managers and people it is shared with can edit.'},
  {value: 'private', label: 'Private', description: 'Only owners, their managers and people it is shared with can see a record.'},
];

/** What the caller may do with one record. */
export type RecordRights = {read: boolean; edit: boolean; delete: boolean; share: boolean; transfer: boolean};

export type RecordShare = {granteeKind: 'user' | 'role'; granteeId: string; granteeName: string | null; access: 'read' | 'edit'; createdAt: string};

export type RecordSharing = {owner: UserReference; version: number; access: RecordRights; shares: RecordShare[]};

export type Member = {id: string; name: string; managerId: string | null};

/** One tracked change (ADR 0017). `field` is `name`, `owner` or a field API name for changes. */
export type HistoryEntry = {
  id: string;
  kind: 'created' | 'changed' | 'updated' | 'deleted' | 'undeleted' | 'archived' | 'unarchived';
  field: string | null;
  oldValue: unknown;
  newValue: unknown;
  oldUser: UserReference;
  newUser: UserReference;
  changedAt: string;
  changedBy: UserReference;
  /** What the change came through (#233); null when it was not recorded. */
  source: ChangeSource;
};

/** Where a change came from (#233), as the server verified it. */
export type SourceKind = 'web' | 'api_client' | 'device' | 'automation' | 'quick_action' | 'assistant' | 'import' | 'system';
export type ChangeSource = {kind: SourceKind; detail: string | null} | null;
const sourceKinds: readonly SourceKind[] = ['web', 'api_client', 'device', 'automation', 'quick_action', 'assistant', 'import', 'system'];

/** Reads a history entry's source; anything this build does not know reads as unrecorded. */
export function sourceFromApi(value: unknown): ChangeSource {
  if (typeof value !== 'object' || value === null) return null;
  const {kind, detail} = value as {kind?: unknown; detail?: unknown};
  const known = sourceKinds.find(item => item === kind);
  if (!known) return null;
  return {kind: known, detail: typeof detail === 'string' && detail ? detail : null};
}

export type HistoryPage = {entries: HistoryEntry[]; related: Record<string, string>; nextCursor: string | null};
export type Role = {id: string; name: string};

export type ObjectSummary = {
  apiName: string;
  label: string;
  pluralLabel: string;
  description: string | null;
  origin: 'system' | 'plugin' | 'workspace';
  keyPrefix: string;
  nameLabel: string;
  inNavigation: boolean;
  sharingModel: SharingModel;
  grantHierarchy: boolean;
  trackHistory: boolean;
  /**
   * Whether records have the standard Notes field (ADR 0051 §4). On unless
   * an administrator turned it off; turned off, records carry no notes.
   */
  notesEnabled: boolean;
  /** The single-value picklist shown as the record's path (ADR 0037 §2). */
  pathField: string | null;
  /**
   * The date or date-time field that holds when a record is scheduled: what
   * the manifest's `calendar_start` names (ADR 0041 §4). List rows offer
   * Reschedule for it. Absent when the server does not say.
   */
  calendarStart?: string | null;
  /** The field, of the start's type, where a scheduled record ends; Reschedule moves it by as much as the start. */
  calendarEnd?: string | null;
  /** The fields the record name is composed from (ADR 0035 G17): the engine writes the name. */
  nameFrom?: NameFrom | null;
  /** How the engine numbers record names (ADR 0045 E4): the engine writes the name. */
  nameAuto?: NameAuto | null;
  version: number;
  access: ObjectAccess;
};

export type ObjectDescription = ObjectSummary & {fields: ObjectField[]};

export type UserReference = {id: string; name?: string} | null;

export type ObjectRecord = {
  id: string;
  name: string;
  owner: UserReference;
  createdAt: string;
  createdBy: UserReference;
  updatedAt: string;
  updatedBy: UserReference;
  version: number;
  isDeleted: boolean;
  /** When the record was archived (ADR 0035 G1); archived records leave default lists but stay readable. */
  archivedAt: string | null;
  /** When it went to the recycle bin, while it is there. */
  deletedAt?: string | null;
  /** The standard Notes field (ADR 0051 §4): long text, `null` when empty or when the object has notes turned off. */
  notes?: string | null;
  values: Record<string, unknown>;
  /** Names of lookup targets the caller can read, by record id. */
  related: Record<string, string>;
  /** The object of each named target, by record id. */
  relatedObjects?: Record<string, string>;
  /** What the caller may do with this record; only single-record reads carry it. */
  rights?: RecordRights;
};

export type RecordPage = {records: ObjectRecord[]; nextCursor: string | null};

/** What an undelete did with the lookups the deletion cleared on other records (ADR 0035 G3): counts only. */
export type LookupRestore = {restored: number; skipped: number};

/** An undeleted record, with what became of the lookups its deletion cleared; null when the server does not say. */
export type RestoredRecord = ObjectRecord & {lookupsRestored: LookupRestore | null};

/** How long a deleted engine record stays in the recycle bin before it is removed for good (ADR 0035 G2). */
export const RECYCLE_BIN_RETENTION_DAYS = 15;

/** Which records a list shows: live ones not archived (the default), archived ones, both, or the recycle bin. */
export type RecordListStatus = 'active' | 'archived' | 'all' | 'deleted';

/** `filters` are equality filters on indexed fields, by API name (`filter[<field>]=<value>` on the API). */
export type RecordListQuery = {search?: string; status?: RecordListStatus; sort?: 'name' | 'created_at' | 'updated_at'; direction?: 'asc' | 'desc'; cursor?: string; limit?: number; filters?: Record<string, string>};

export type ValidationIssue = {field: string; code: string; detail: string};

/** What a phone number is, as its country's numbering plan tells it: `other` when the plan cannot place it as either, or for a service number. */
export type PhoneKind = 'mobile' | 'landline' | 'other';

/** A typed value as a save would store it; `phone` for a valid phone number. */
export type CheckedValue = {value: unknown; phone: {kind: PhoneKind; country: string | null} | null};

function checkedFromApi(body: {value?: unknown; phone?: unknown}): CheckedValue {
  const phone = body.phone !== null && typeof body.phone === 'object' ? body.phone as {kind?: unknown; country?: unknown} : null;
  const kind = phone && (phone.kind === 'mobile' || phone.kind === 'landline' || phone.kind === 'other') ? phone.kind : null;
  return {value: body.value ?? null, phone: kind ? {kind, country: typeof phone?.country === 'string' ? phone.country : null} : null};
}

/** What deleting a field takes with it: files erased later (ADR 0055 §5), and quick actions deleted at once (ADR 0032 §4). */
export type FieldDeletionPreview = {files: number; quickActions: number};

export type ObjectsErrorReason = 'missing' | 'denied' | 'invalid' | 'conflict' | 'unavailable';

export class ObjectsApiError extends Error {
  constructor(readonly reason: ObjectsErrorReason, readonly code = '', readonly issues: ValidationIssue[] = []) {
    super(code === LOCAL_UNAVAILABLE ? 'Not available in a local workspace.' : messages[reason]);
  }

  /** The app's local workspace does not serve this (ADR 0024, "Standalone workspaces"). */
  get localUnavailable(): boolean {
    return this.code === LOCAL_UNAVAILABLE;
  }
}

/** What a local workspace on a device answers for anything it does not serve. */
export const LOCAL_UNAVAILABLE = 'local.unavailable';

const messages: Record<ObjectsErrorReason, string> = {
  missing: 'This item is not available.',
  denied: 'You do not have permission to do that.',
  invalid: 'Some values need attention.',
  conflict: 'This changed since you opened it, or conflicts with another record.',
  unavailable: 'The service is unavailable. Try again in a moment.',
};

export type NewObject = {name: string; label: string; plural_label: string; description?: string; name_label?: string; in_navigation?: boolean; sharing_model?: SharingModel; grant_hierarchy?: boolean; track_history?: boolean; notes_enabled?: boolean};
export type NameFrom = {fields: string[]; separator: string};
export type ObjectChanges = {sharing_model?: SharingModel; grant_hierarchy?: boolean; in_navigation?: boolean; track_history?: boolean; path_field?: string | null; calendar_start?: string | null; calendar_end?: string | null; notes_enabled?: boolean};
export type FieldChanges = {track_history?: boolean; label?: string; required?: boolean; lookup_filter?: string | null; shown_for?: ShownFor | null; reference_objects?: string[]; read_permission?: string | null; write_permission?: string | null; options?: PicklistOption[]};
export type NewField = {name: string; label: string; field_type: FieldType; required?: boolean; unique?: boolean; indexed?: boolean; track_history?: boolean; options?: {value: string; label: string; default?: boolean}[]; reference_object?: string; reference_objects?: string[]; delete_behaviour?: 'clear' | 'restrict'; hierarchy?: boolean; shown_for?: ShownFor; lookup_filter?: string; formula?: string; formula_type?: FieldType; scale?: number; rollup?: {function: RollupFunction; object: string; relationship: string; field?: string}; read_permission?: string; write_permission?: string};
export type RolePermission = {roleId: string; roleName: string; access: ObjectAccess};

/** A validation rule (ADR 0021): the save is blocked when `condition` is true. */
/** `ownerPlugin` names the plugin whose manifest declares the rule (`plugin` in the API): the workspace may turn it off and on, and change or delete it not. */
export type ValidationRule = {name: string; description: string | null; condition: string; message: string; errorField: string | null; active: boolean; version: number; ownerPlugin?: string | null};
export type NewValidationRule = {name: string; description?: string | null; condition: string; message: string; error_field?: string | null; active?: boolean};
export type ValidationRuleChanges = {description?: string | null; condition?: string; message?: string; error_field?: string | null; active?: boolean};
/** A quick action (ADR 0032): a record-page shortcut that updates chosen fields or creates a related record. */
export type QuickActionKind = 'update' | 'create';
/** `fields` and `presets` use field API names, `name` meaning the record name. Create actions name the child object and its reference field. */
export type QuickAction = {name: string; label: string; kind: QuickActionKind; position: number; targetObject: string | null; targetField: string | null; fields: string[]; presets: Record<string, unknown>; version: number; offeredWhen?: OfferedWhen | null; ownerPlugin?: string | null; /** It always asks for a second press before it runs, whatever it asks for; a plugin declares it. */ confirm?: boolean; /** It prepares a message for the member to send from their own phone (ADR 0041 §9). */ message?: boolean};
/** An update action offered only while one of the object's picklists holds one of `values`. */
export type OfferedWhen = {field: string; values: string[]};
export type NewQuickAction = {name: string; label: string; kind: QuickActionKind; position?: number; target_object?: string; target_field?: string; fields?: string[]; presets?: Record<string, unknown>; offered_when?: OfferedWhen};
/** Kind and target are fixed once an action exists. */
export type QuickActionChanges = {label?: string; position?: number; fields?: string[]; presets?: Record<string, unknown>};
/** The most characters of a message, counted whole: the engine cuts one to 300, and the shell refuses more. */
export const MESSAGE_BODY_MAX = 300;

/** A number as the engine writes one: an optional `+` and 7 to 15 digits. */
export const isMessageNumber = (to: string) => /^\+?\d{7,15}$/.test(to);

/** A text a message can be: not blank, and at most 300 whole characters. */
export const isMessageBody = (body: string) => body.trim() !== '' && Array.from(body).length <= MESSAGE_BODY_MAX;

/**
 * The message an action prepared for one record, written by the engine as
 * the member: the number, a leading `+` and digits, and the merged text;
 * or why there is none.
 */
export type PreparedMessage = {status: 'ready'; to: string; body: string} | {status: 'no_number' | 'not_here' | 'unprepared'};

/**
 * A prepared message of the documented shape. `no_number`: no number the
 * member may use; `not_here`: a record it needs is not on this device;
 * `unprepared`: the text cannot be written. Anything else, a text longer
 * than a message is among it, is an error, never "no number".
 */
export function preparedMessageFromApi(value: unknown): PreparedMessage {
  if (typeof value === 'object' && value !== null && !Array.isArray(value)) {
    const answer = value as Record<string, unknown>;
    if (answer.status === 'ready' && typeof answer.to === 'string' && isMessageNumber(answer.to) && typeof answer.body === 'string' && isMessageBody(answer.body)) {
      return {status: 'ready', to: answer.to, body: answer.body};
    }
    if (answer.status === 'no_number' || answer.status === 'not_here' || answer.status === 'unprepared') return {status: answer.status};
  }
  throw new ObjectsApiError('unavailable');
}

/** A detail a message template may hold: what to write, and how it reads. */
export type MergeField = {token: string; kind: 'member_first_name' | 'member_name' | 'workspace_name' | 'field'; label: string | null; via: string | null};
/**
 * The message an action prepares for the member to send from their own
 * phone (ADR 0041 §9): the workspace's own text, or null while it uses the
 * plugin's, given by language.
 */
export type ActionMessageTemplate = {action: string; label: string; version: number; body: string | null; defaults: Record<string, string>; mergeFields: MergeField[]; maxTemplateLength: number; maxLength: number; /** Whether this member may change the text: only who manages objects may. */ canEdit: boolean; /** Details the text names that are no longer available. */ stale: string[]; /** Whether more details exist than are listed. */ mergeFieldsTruncated: boolean};
type ApiActionMessage = {action?: {name?: unknown; label?: unknown; version?: unknown; message?: {body?: unknown; defaults?: unknown} | null}; merge_fields?: unknown; max_template_length?: unknown; max_length?: unknown; can_edit?: unknown; stale?: unknown; merge_fields_truncated?: unknown};
const mergeKinds: ReadonlySet<string> = new Set(['member_first_name', 'member_name', 'workspace_name', 'field']);
/** A template of the documented shape, or null. */
/** A number to dial, and whose it is when the member may read a name for it. */
export type RecordCall = {number: string; name?: string};

/** Whom a record's Call dials; `null` when nobody, or when the answer is not of the documented shape. */
export function recordCallFromApi(value: unknown): RecordCall | null {
  if (typeof value !== 'object' || value === null) return null;
  const {number, name} = value as {number?: unknown; name?: unknown};
  if (typeof number !== 'string' || !number) return null;
  return {number, ...(typeof name === 'string' && name.trim() ? {name} : {})};
}

export function actionMessageFromApi(value: ApiActionMessage): ActionMessageTemplate | null {
  const action = value.action;
  if (!action || typeof action.name !== 'string' || typeof action.label !== 'string' || typeof action.version !== 'number' || !action.message) return null;
  const defaults: Record<string, string> = {};
  if (typeof action.message.defaults === 'object' && action.message.defaults !== null) {
    for (const [locale, text] of Object.entries(action.message.defaults as Record<string, unknown>)) if (typeof text === 'string') defaults[locale] = text;
  }
  const mergeFields = (Array.isArray(value.merge_fields) ? value.merge_fields : []).flatMap((field: unknown): MergeField[] => {
    if (typeof field !== 'object' || field === null) return [];
    const {token, kind, label, via} = field as Record<string, unknown>;
    if (typeof token !== 'string' || typeof kind !== 'string' || !mergeKinds.has(kind)) return [];
    return [{token, kind: kind as MergeField['kind'], label: typeof label === 'string' ? label : null, via: typeof via === 'string' ? via : null}];
  });
  return {
    action: action.name, label: action.label, version: action.version,
    body: typeof action.message.body === 'string' ? action.message.body : null,
    defaults, mergeFields,
    maxTemplateLength: typeof value.max_template_length === 'number' ? value.max_template_length : 500,
    maxLength: typeof value.max_length === 'number' ? value.max_length : 300,
    canEdit: value.can_edit !== false,
    stale: (Array.isArray(value.stale) ? value.stale : []).filter((token: unknown): token is string => typeof token === 'string'),
    mergeFieldsTruncated: value.merge_fields_truncated === true,
  };
}
/** Quick actions per object (ADR 0032 §2). */
export const quickActionsMax = 10;
/** The workspace's assistant switch (ADR 0034 §4): off, at version 0, until an administrator turns it on. */
export type AssistantSettings = {enabled: boolean; version: number};
/** One object's assistant policy. Writable, indexable and offered actions each require exposed; `name` in `excludedFields` is the record name. */
export type AssistantPolicy = {object: string; exposed: boolean; writable: boolean; indexable: boolean; excludedFields: string[]; offeredActions: string[]; version: number};
export type AssistantPolicyChanges = {exposed?: boolean; writable?: boolean; indexable?: boolean; excluded_fields?: string[]; offered_actions?: string[]};
type ApiAssistantPolicy = {object: string; exposed?: unknown; writable?: unknown; indexable?: unknown; excluded_fields?: unknown; offered_actions?: unknown; version?: unknown};
const stringList = (value: unknown): string[] => Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
export function assistantPolicyFromApi(policy: ApiAssistantPolicy): AssistantPolicy {
  return {object: policy.object, exposed: policy.exposed === true, writable: policy.writable === true, indexable: policy.indexable === true, excludedFields: stringList(policy.excluded_fields), offeredActions: stringList(policy.offered_actions), version: typeof policy.version === 'number' ? policy.version : 0};
}
export function assistantSettingsFromApi(settings: {enabled?: unknown; version?: unknown}): AssistantSettings {
  return {enabled: settings.enabled === true, version: typeof settings.version === 'number' ? settings.version : 0};
}
/** Record-triggered automations (ADR 0022). */
export type AutomationTrigger = 'create' | 'update' | 'create_or_update' | 'delete' | 'undelete';
export type AutomationTiming = 'before_save' | 'after_save' | 'async' | 'scheduled';
/** When a scheduled automation runs: minutes after (or before) a date field, or the change. */
export type Schedule = {offset_minutes: number; from?: string | null};
/** Sets `field` to the value of `formula`, evaluated on the saved record. */
export type Assignment = {field: string; formula: string};
/** `when`, when set, is a formula the action runs under (ADR 0022 §7). */
export type AutomationAction =
  | {type: 'update_record'; when?: string; values: Assignment[]}
  | {type: 'update_related'; when?: string; lookup: string; previous?: boolean; values: Assignment[]}
  | {type: 'create_record'; when?: string; object: string; values: Assignment[]}
  | {type: 'publish_event'; when?: string; event: string; values: Assignment[]}
  /** Text composed from related records (ADR 0045 E10); without `lookup`, on the record itself. */
  | {type: 'compose_text'; when?: string; lookup?: string; previous?: boolean; field: string; only_while: string; related_object: string; related_lookup: string; filter?: string; order_by: string; first: string; shared: string};
export type Automation = {name: string; description: string | null; trigger: AutomationTrigger; timing: AutomationTiming; condition: string | null; actions: AutomationAction[]; schedule: Schedule | null; active: boolean; version: number};
export type NewAutomation = {name: string; description?: string; trigger: AutomationTrigger; timing: AutomationTiming; condition?: string; actions: AutomationAction[]; schedule?: Schedule; active?: boolean};
/** Empty text clears the description or condition. */
export type AutomationChanges = {description?: string; trigger?: AutomationTrigger; condition?: string; actions?: AutomationAction[]; schedule?: Schedule; active?: boolean};
/** A queued background or scheduled run (ADR 0022 §6). */
export type AutomationJob = {id: string; record: string; scheduled: boolean; dueAt: string; status: 'pending' | 'running' | 'succeeded' | 'failed' | 'cancelled'; attempts: number; lastError: string | null};
export const automationTriggers: {value: AutomationTrigger; label: string}[] = [
  {value: 'create', label: 'A record is created'},
  {value: 'update', label: 'A record is updated'},
  {value: 'create_or_update', label: 'A record is created or updated'},
  {value: 'delete', label: 'A record is deleted'},
  {value: 'undelete', label: 'A record is restored'},
];
/** One time an automation acted (ADR 0022 §5). */
export type AutomationRun = {id: string; record: string; event: 'create' | 'update' | 'delete' | 'undelete'; outcome: 'succeeded' | 'failed'; detail: string | null; saves: number; ranAt: string; ranBy: UserReference | null};
export type AutomationRunPage = {runs: AutomationRun[]; nextCursor: string | null};
export type SearchHit = {id: string; name: string; fields: Record<string, unknown>};
export type SearchGroup = {object: string; label: string; pluralLabel: string; records: SearchHit[]; hasMore: boolean};
export type SearchOptions = {object?: string; limit?: number};
export type QueryColumn = {key: string; type: string};
/** Rows are keyed by each selected item; record rows always carry `id`. */
export type QueryResult = {object: string; columns: QueryColumn[]; rows: Record<string, unknown>[]; nextCursor: string | null};
export type QueryOptions = {cursor?: string; pageSize?: number; includeDeleted?: boolean; includeArchived?: boolean};

/** How a saved report shows its rows (ADR 0027). */
export type ReportChart = 'table' | 'bar' | 'line' | 'pie' | 'metric';
export const reportCharts: readonly {value: ReportChart; label: string}[] = [
  {value: 'table', label: 'Table'},
  {value: 'bar', label: 'Bar chart'},
  {value: 'line', label: 'Line chart'},
  {value: 'pie', label: 'Pie chart'},
  {value: 'metric', label: 'Single number'},
];
/** A saved report: a record query with a name and a way to show it. */
export type Report = {
  id: string;
  name: string;
  description: string | null;
  query: string;
  chart: ReportChart;
  labelColumn: string | null;
  valueColumn: string | null;
  visibility: 'private' | 'workspace';
  owner: UserReference;
  version: number;
  updatedAt: string;
  /** Whether the member may change or delete it: its owner, or a manager. */
  canEdit: boolean;
  /** The plugin that provides it (ADR 0037 §5), if any. */
  ownerPlugin: string | null;
};
export type ReportInput = {name: string; description?: string | null; query: string; chart: ReportChart; label_column?: string | null; value_column?: string | null; visibility: 'private' | 'workspace'};

export type ObjectsClient = {
  /** Saved reports the member sees (ADR 0027). */
  listReports(signal?: AbortSignal): Promise<{reports: Report[]; canManage: boolean}>;
  /** A report and a page of its rows, run as the member. */
  runReport(id: string, options?: {cursor?: string}, signal?: AbortSignal): Promise<{report: Report; result: QueryResult}>;
  createReport(input: ReportInput): Promise<Report>;
  updateReport(id: string, version: number, changes: Partial<ReportInput>): Promise<Report>;
  deleteReport(id: string, version: number): Promise<void>;
  listObjects(signal?: AbortSignal): Promise<{objects: ObjectSummary[]; canManage: boolean}>;
  describe(apiName: string, signal?: AbortSignal): Promise<ObjectDescription>;
  createObject(input: NewObject): Promise<ObjectDescription>;
  updateObject(apiName: string, version: number, changes: ObjectChanges): Promise<ObjectDescription>;
  createField(apiName: string, input: NewField): Promise<ObjectField>;
  updateField(apiName: string, field: string, version: number, changes: FieldChanges): Promise<ObjectField>;
  deleteField(apiName: string, field: string, version: number, signal?: AbortSignal): Promise<void>;
  /** What deleting the field would take with it: to tell the member, never to decide by. */
  previewFieldDeletion(apiName: string, field: string, signal?: AbortSignal): Promise<FieldDeletionPreview>;
  /** The permissions a field may name (G5), for administrators who manage objects. */
  fieldPermissions(signal?: AbortSignal): Promise<FieldPermissionChoice[]>;
  permissions(apiName: string, signal?: AbortSignal): Promise<RolePermission[]>;
  setPermission(apiName: string, roleId: string, access: ObjectAccess): Promise<ObjectAccess>;
  listRecords(apiName: string, query: RecordListQuery, signal?: AbortSignal): Promise<RecordPage>;
  getRecord(apiName: string, id: string, signal?: AbortSignal): Promise<ObjectRecord>;
  /** Whom the record's Call dials, when a plugin says so for its object (ADR 0041 §8). */
  recordCall?(apiName: string, id: string, signal?: AbortSignal): Promise<{declared: boolean; call: RecordCall | null}>;
  createRecord(apiName: string, values: Record<string, unknown>): Promise<ObjectRecord>;
  updateRecord(apiName: string, id: string, version: number, values: Record<string, unknown>): Promise<ObjectRecord>;
  /**
   * Runs an update quick action on a record, as the member: the server
   * checks it is offered, sets its presets and only the fields it asks for.
   */
  runQuickAction(apiName: string, id: string, action: string, version: number, values: Record<string, unknown>): Promise<ObjectRecord>;
  deleteRecord(apiName: string, id: string, version: number): Promise<ObjectRecord>;
  undeleteRecord(apiName: string, id: string, version: number): Promise<RestoredRecord>;
  /** Deleted records of every object the member may see (ADR 0056). */
  listBin(query: BinQuery, signal?: AbortSignal): Promise<BinPage>;
  /** The objects with such a record. */
  binTypes(signal?: AbortSignal): Promise<BinType[]>;
  /** What deleting records of the bin for good would take (ADR 0056 §5), at most 100; nothing is deleted. */
  previewBinDeletion(records: readonly BinChoice[], signal?: AbortSignal): Promise<BinPreview>;
  /** Deletes records of the bin for good, at most 100, each with the linked ones the member was told of. */
  deleteFromBin(records: readonly (BinChoice & {linked: number})[]): Promise<BinDeletion>;
  /** What emptying the bin would take. */
  binToEmpty(signal?: AbortSignal): Promise<BinToEmpty>;
  /** Empties the next batch of the bin; `count` is what the member was asked about, then what the last batch left. */
  emptyBin(batch: EmptyRequest): Promise<BinBatch>;
  /** Archives a record (ADR 0035 G1); an edit, so it needs edit access. */
  archiveRecord(apiName: string, id: string, version: number): Promise<ObjectRecord>;
  /** Brings an archived record back to default lists. */
  unarchiveRecord(apiName: string, id: string, version: number): Promise<ObjectRecord>;
  getSharing(apiName: string, id: string, signal?: AbortSignal): Promise<RecordSharing>;
  history(apiName: string, id: string, cursor?: string, signal?: AbortSignal): Promise<HistoryPage>;
  /** The first records of each related list of a record (ADR 0028). */
  relatedLists(apiName: string, id: string, signal?: AbortSignal): Promise<RelatedList[]>;
  /** One more page of one related list. */
  relatedRecords(apiName: string, id: string, child: string, field: string, cursor: string, signal?: AbortSignal): Promise<RelatedList>;
  /** A record's Activity timeline (ADR 0033 §4); `cursor` asks for the next page of past records. */
  timeline(apiName: string, id: string, cursor?: string, signal?: AbortSignal): Promise<Timeline>;
  /** The records a lookup may point at, within its filter; a related-to field names the `target` object to list. */
  /** `record` is the record being edited, which a filter's `$record.id` names (ADR 0045 E1); left out for a new record. */
  lookupCandidates(apiName: string, field: string, search: string, signal?: AbortSignal, target?: string, record?: string): Promise<{records: RecordLink[]; nextCursor: string | null}>;
  /**
   * Checks a value typed into a field the member may set, as a save would: the value it would store (a phone
   * number in international format, with its kind and country), or an `invalid` error with the issue. Nothing is saved.
   */
  checkValue(apiName: string, field: string, value: unknown, signal?: AbortSignal): Promise<CheckedValue>;
  share(apiName: string, id: string, kind: 'user' | 'role', granteeId: string, access: 'read' | 'edit'): Promise<void>;
  unshare(apiName: string, id: string, kind: 'user' | 'role', granteeId: string): Promise<void>;
  changeOwner(apiName: string, id: string, ownerId: string, version: number): Promise<ObjectRecord>;
  validationRules(apiName: string, signal?: AbortSignal): Promise<ValidationRule[]>;
  createValidationRule(apiName: string, input: NewValidationRule): Promise<ValidationRule>;
  updateValidationRule(apiName: string, name: string, version: number, changes: ValidationRuleChanges): Promise<ValidationRule>;
  deleteValidationRule(apiName: string, name: string, version: number, signal?: AbortSignal): Promise<void>;
  /** An object's quick actions, by position then name (ADR 0032). */
  quickActions(apiName: string, signal?: AbortSignal): Promise<QuickAction[]>;
  createQuickAction(apiName: string, input: NewQuickAction): Promise<QuickAction>;
  updateQuickAction(apiName: string, name: string, version: number, changes: QuickActionChanges): Promise<QuickAction>;
  deleteQuickAction(apiName: string, name: string, version: number, signal?: AbortSignal): Promise<void>;
  /** The messages an object's actions prepare (ADR 0041 §9), for whoever may customise it. */
  actionMessages?(apiName: string, signal?: AbortSignal): Promise<ActionMessageTemplate[]>;
  /** Saves the workspace's own text for an action's message; null goes back to the plugin's. */
  updateActionMessage?(apiName: string, action: string, version: number, body: string | null): Promise<ActionMessageTemplate>;
  /** What a text would write as an action's message, with sample details: the engine's own writing, refused as a save would be; null when it comes out empty and no message would be prepared. Nothing is saved. */
  previewActionMessage?(apiName: string, action: string, body: string, signal?: AbortSignal): Promise<string | null>;
  /** The message an action prepares for one record, written by the engine as the member. Nothing is sent or stored. */
  prepareActionMessage?(apiName: string, record: string, action: string, locale: string): Promise<PreparedMessage>;
  /** The workspace's assistant switch (ADR 0034 §4). */
  assistantSettings(signal?: AbortSignal): Promise<AssistantSettings>;
  updateAssistantSettings(version: number, enabled: boolean): Promise<AssistantSettings>;
  /** One object's assistant policy; every setting is off until turned on. */
  assistantPolicy(apiName: string, signal?: AbortSignal): Promise<AssistantPolicy>;
  updateAssistantPolicy(apiName: string, version: number, changes: AssistantPolicyChanges): Promise<AssistantPolicy>;
  automations(apiName: string, signal?: AbortSignal): Promise<Automation[]>;
  createAutomation(apiName: string, input: NewAutomation): Promise<Automation>;
  updateAutomation(apiName: string, name: string, version: number, changes: AutomationChanges): Promise<Automation>;
  deleteAutomation(apiName: string, name: string, version: number, signal?: AbortSignal): Promise<void>;
  automationRuns(apiName: string, name: string, cursor?: string, signal?: AbortSignal): Promise<AutomationRunPage>;
  automationJobs(apiName: string, name: string, signal?: AbortSignal): Promise<AutomationJob[]>;
  changeAutomationJob(apiName: string, name: string, id: string, change: 'retry' | 'cancel'): Promise<AutomationJob>;
  /** Global search across searchable objects (ADR 0020). */
  search(q: string, options?: SearchOptions, signal?: AbortSignal): Promise<SearchGroup[]>;
  /** Runs a record query (ADR 0019) as the signed-in member. */
  query(q: string, options?: QueryOptions, signal?: AbortSignal): Promise<QueryResult>;
  members(signal?: AbortSignal): Promise<{members: Member[]; canManage: boolean}>;
  roles(signal?: AbortSignal): Promise<Role[]>;
  setManager(userId: string, managerId: string | null): Promise<void>;
  /**
   * Creates several records in one request, all or none (ADR 0023): a
   * later value `"@{reference.id}"` names an earlier operation's record.
   * One result per operation, in order.
   */
  composite(operations: readonly CompositeCreate[]): Promise<CompositeResult[]>;
};

type ApiField = {api_name: string; label: string; description: string | null; field_type: FieldType; origin: ObjectField['origin']; required: boolean; unique: boolean; indexed: boolean; track_history?: boolean; options?: PicklistOption[]; reference_object: string | null; reference_objects?: string[] | null; delete_behaviour: ObjectField['deleteBehaviour']; hierarchy?: boolean; shown_for?: unknown; lookup_filter?: string | null; formula?: string | null; formula_type?: FieldType | null; rollup?: FieldRollup | null; read_permission?: string | null; write_permission?: string | null; access?: {read?: unknown; edit?: unknown}; version: number};
type ApiHistory = {id: string; kind: HistoryEntry['kind']; field: string | null; old_value: unknown; new_value: unknown; old_user?: UserReference; new_user?: UserReference; changed_at: string; changed_by: UserReference; source?: unknown};
type ApiObject = {api_name: string; label: string; plural_label: string; description: string | null; origin: ObjectSummary['origin']; key_prefix: string; name_label: string; in_navigation: boolean; sharing_model?: SharingModel; grant_hierarchy?: boolean; track_history?: boolean; notes_enabled?: boolean; path_field?: string | null; calendar_start?: string | null; calendar_end?: string | null; name_from?: NameFrom | null; name_auto?: unknown; version: number; access?: ObjectAccess; fields?: ApiField[]};
type ApiShare = {grantee_kind: 'user' | 'role'; grantee_id: string; grantee_name: string | null; access: 'read' | 'edit'; created_at: string};
type ApiRecord = Record<string, unknown> & {id: string; name: string; owner: UserReference; created_at: string; created_by: UserReference; updated_at: string; updated_by: UserReference; version: number; is_deleted: boolean; related?: Record<string, string>; access?: RecordRights};

const standardKeys = new Set(['id', 'object', 'name', 'notes', 'owner', 'created_at', 'created_by', 'updated_at', 'updated_by', 'touched_at', 'version', 'archived_at', 'is_deleted', 'deleted_at', 'deleted_by', 'related', 'related_objects', 'access', 'lookups_restored']);

type ApiRule = {name: string; description: string | null; condition: string; message: string; error_field: string | null; active: boolean; version: number; plugin?: unknown};
export function ruleFromApi(rule: ApiRule): ValidationRule {
  return {name: rule.name, description: rule.description ?? null, condition: rule.condition, message: rule.message, errorField: rule.error_field ?? null, active: rule.active === true, version: rule.version, ownerPlugin: typeof rule.plugin === 'string' ? rule.plugin : null};
}
type ApiQuickAction = {name: string; label: string; kind: QuickActionKind; position: number; target_object?: string | null; target_field?: string | null; fields?: unknown; presets?: unknown; version: number; offered_when?: unknown; plugin?: unknown; confirm?: unknown; message?: unknown};
function offeredWhenFromApi(value: unknown): OfferedWhen | null {
  if (typeof value !== 'object' || value === null) return null;
  const {field, values} = value as {field?: unknown; values?: unknown};
  if (typeof field !== 'string' || !Array.isArray(values)) return null;
  return {field, values: values.filter((item): item is string => typeof item === 'string')};
}
export function quickActionFromApi(action: ApiQuickAction): QuickAction {
  const presets = typeof action.presets === 'object' && action.presets !== null && !Array.isArray(action.presets) ? {...action.presets as Record<string, unknown>} : {};
  const fields = Array.isArray(action.fields) ? action.fields.filter((field): field is string => typeof field === 'string') : [];
  return {name: action.name, label: action.label, kind: action.kind === 'create' ? 'create' : 'update', position: typeof action.position === 'number' ? action.position : 0, targetObject: action.target_object ?? null, targetField: action.target_field ?? null, fields, presets, version: action.version, offeredWhen: offeredWhenFromApi(action.offered_when), ownerPlugin: typeof action.plugin === 'string' ? action.plugin : null, confirm: action.confirm === true, ...(typeof action.message === 'object' && action.message !== null ? {message: true} : {})};
}
type ApiRun = {id: string; record: string; event: AutomationRun['event']; outcome: AutomationRun['outcome']; detail: string | null; saves: number; ran_at: string; ran_by: UserReference | null};
export function runFromApi(run: ApiRun): AutomationRun {
  return {id: run.id, record: run.record, event: run.event, outcome: run.outcome, detail: run.detail ?? null, saves: run.saves, ranAt: run.ran_at, ranBy: run.ran_by ?? null};
}
type ApiAutomation = {name: string; description: string | null; trigger: AutomationTrigger; timing: AutomationTiming; condition: string | null; actions: AutomationAction[]; schedule?: Schedule | null; active: boolean; version: number};
type ApiJob = {id: string; record: string; scheduled: boolean; due_at: string; status: AutomationJob['status']; attempts: number; last_error: string | null};
export function jobFromApi(job: ApiJob): AutomationJob {
  return {id: job.id, record: job.record, scheduled: job.scheduled, dueAt: job.due_at, status: job.status, attempts: job.attempts, lastError: job.last_error ?? null};
}
export function automationFromApi(automation: ApiAutomation): Automation {
  return {name: automation.name, description: automation.description ?? null, trigger: automation.trigger, timing: automation.timing, condition: automation.condition ?? null, actions: Array.isArray(automation.actions) ? automation.actions : [], schedule: automation.schedule ?? null, active: automation.active === true, version: automation.version};
}
/** A field's `shown_for` as sent, or `null` when it is missing or malformed. */
function shownForFromApi(value: unknown): ShownFor | null {
  if (typeof value !== 'object' || value === null) return null;
  const {field, values} = value as {field?: unknown; values?: unknown};
  if (typeof field !== 'string' || !Array.isArray(values)) return null;
  return {field, values: values.filter((item): item is string => typeof item === 'string')};
}

export function fieldFromApi(field: ApiField): ObjectField {
  return {apiName: field.api_name, label: field.label, description: field.description ?? null, type: field.field_type, origin: field.origin, required: field.required, unique: field.unique, indexed: field.indexed, options: Array.isArray(field.options) ? field.options : [], referenceObject: field.reference_object ?? null, referenceObjects: Array.isArray(field.reference_objects) ? field.reference_objects.filter(item => typeof item === 'string') : null, deleteBehaviour: field.delete_behaviour ?? null, hierarchy: field.hierarchy === true, shownFor: shownForFromApi(field.shown_for), lookupFilter: field.lookup_filter ?? null, trackHistory: field.track_history === true, formula: field.formula ?? null, formulaType: field.formula_type ?? null, rollup: field.rollup ?? null, readPermission: field.read_permission ?? null, writePermission: field.write_permission ?? null, access: {read: field.access?.read !== false, edit: field.access?.read !== false && field.access?.edit !== false}, version: field.version};
}

/** A JSON object of strings, dropping anything else. */
function stringMap(value: unknown): Record<string, string> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  return Object.fromEntries(Object.entries(value).filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
}

export /** A composed name from the API, or `null` when the object has none or sent something else. */
function nameFromApi(value: unknown): NameFrom | null {
  if (!value || typeof value !== 'object') return null;
  const {fields, separator} = value as {fields?: unknown; separator?: unknown};
  if (!Array.isArray(fields) || !fields.every(field => typeof field === 'string')) return null;
  return {fields, separator: typeof separator === 'string' ? separator : ' '};
}

/** Numbered record names: a prefix, then the object's next number padded to `digits`. */
export type NameAuto = {prefix: string; digits: number};

/** A numbered name from the API, or `null` when the object has none or sent something else. */
function nameAutoApi(value: unknown): NameAuto | null {
  if (!value || typeof value !== 'object') return null;
  const {prefix, digits} = value as {prefix?: unknown; digits?: unknown};
  if (typeof digits !== 'number') return null;
  return {prefix: typeof prefix === 'string' ? prefix : '', digits};
}

/** Whether the engine writes the record name, composed (ADR 0035 G17) or numbered (ADR 0045 E4), so forms do not ask for it. */
export function engineNamed(object: Pick<ObjectDescription, 'nameFrom' | 'nameAuto'>): boolean {
  return Boolean(object.nameFrom || object.nameAuto);
}

function objectFromApi(object: ApiObject): ObjectDescription {
  return {apiName: object.api_name, label: object.label, pluralLabel: object.plural_label, description: object.description ?? null, origin: object.origin, keyPrefix: object.key_prefix, nameLabel: object.name_label, inNavigation: object.in_navigation, sharingModel: object.sharing_model ?? 'read_write', grantHierarchy: object.grant_hierarchy !== false, trackHistory: object.track_history === true, notesEnabled: object.notes_enabled !== false, pathField: typeof object.path_field === 'string' ? object.path_field : null, ...(typeof object.calendar_start === 'string' ? {calendarStart: object.calendar_start} : {}), ...(typeof object.calendar_end === 'string' ? {calendarEnd: object.calendar_end} : {}), nameFrom: nameFromApi(object.name_from), nameAuto: nameAutoApi(object.name_auto), version: object.version, access: object.access ?? noAccess, fields: (object.fields ?? []).map(fieldFromApi)};
}

type ApiReport = {id: string; name: string; description: string | null; query: string; chart: ReportChart; label_column: string | null; value_column: string | null; visibility: 'private' | 'workspace'; owner?: UserReference; version: number; updated_at: string; can_edit?: boolean; owner_plugin?: string | null};

type ApiRelated = {object: string; object_label: string; object_plural_label: string; field: string; field_label: string; master_detail: boolean; data: unknown[]; next_cursor: string | null};

function linksFromApi(rows: unknown[]): RecordLink[] {
  return rows.flatMap(row => {
    if (typeof row !== 'object' || row === null) return [];
    const {id, name} = row as Record<string, unknown>;
    return typeof id === 'string' ? [{id, name: typeof name === 'string' ? name : id}] : [];
  });
}

function relatedFromApi(list: ApiRelated): RelatedList {
  return {object: list.object, objectLabel: list.object_label, objectPluralLabel: list.object_plural_label, field: list.field, fieldLabel: list.field_label, masterDetail: list.master_detail === true, records: linksFromApi(list.data ?? []), nextCursor: list.next_cursor ?? null};
}

type ApiTimelineItem = {object?: unknown; object_label?: unknown; id?: unknown; name?: unknown; date?: unknown; date_field?: unknown; date_type?: unknown; created_at?: unknown; open?: unknown; through?: unknown; details?: unknown};

const text = (value: unknown): string => typeof value === 'string' ? value : '';

function timelineItemFromApi(item: ApiTimelineItem): TimelineItem {
  const details = Array.isArray(item.details) ? item.details.flatMap(detail => {
    if (typeof detail !== 'object' || detail === null) return [];
    const {field, label, value} = detail as Record<string, unknown>;
    return typeof value === 'string' ? [{field: text(field), label: text(label), value}] : [];
  }) : [];
  return {object: text(item.object), objectLabel: text(item.object_label), id: text(item.id), name: text(item.name) || text(item.id), date: typeof item.date === 'string' ? item.date : null, dateField: text(item.date_field), dateType: item.date_type === 'date_time' ? 'date_time' : 'date', createdAt: typeof item.created_at === 'string' ? item.created_at : null, open: item.open === true, through: text(item.through), details};
}

export function timelineFromApi(body: {sources?: unknown; open?: unknown; open_more?: unknown; past?: unknown; next_cursor?: unknown; actions?: unknown}): Timeline {
  const items = (value: unknown) => Array.isArray(value) ? value.filter((item): item is ApiTimelineItem => typeof item === 'object' && item !== null).map(timelineItemFromApi) : [];
  return {sources: typeof body.sources === 'number' ? body.sources : 0, open: items(body.open), openMore: body.open_more === true, past: items(body.past), nextCursor: typeof body.next_cursor === 'string' ? body.next_cursor : null, actions: Array.isArray(body.actions) ? body.actions.filter((name): name is string => typeof name === 'string') : []};
}

function reportFromApi(report: ApiReport): Report {
  return {id: report.id, name: report.name, description: report.description ?? null, query: report.query, chart: report.chart, labelColumn: report.label_column ?? null, valueColumn: report.value_column ?? null, visibility: report.visibility, owner: report.owner ?? null, version: report.version, updatedAt: report.updated_at, canEdit: report.can_edit === true, ownerPlugin: typeof report.owner_plugin === 'string' ? report.owner_plugin : null};
}

function lookupRestoreFromApi(value: unknown): LookupRestore | null {
  if (typeof value !== 'object' || value === null) return null;
  const {restored, skipped} = value as Record<string, unknown>;
  return typeof restored === 'number' && typeof skipped === 'number' ? {restored, skipped} : null;
}

export function recordFromApi(record: ApiRecord): ObjectRecord {
  const values: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(record)) if (!standardKeys.has(key)) values[key] = value;
  return {id: record.id, name: record.name, owner: record.owner ?? null, createdAt: record.created_at, createdBy: record.created_by ?? null, updatedAt: record.updated_at, updatedBy: record.updated_by ?? null, version: record.version, isDeleted: record.is_deleted === true, archivedAt: typeof record.archived_at === 'string' ? record.archived_at : null, ...(typeof record.deleted_at === 'string' ? {deletedAt: record.deleted_at} : {}), notes: typeof record.notes === 'string' ? record.notes : null, values, related: record.related && typeof record.related === 'object' ? Object.fromEntries(Object.entries(record.related).filter(([, name]) => typeof name === 'string')) : {}, relatedObjects: stringMap(record.related_objects), ...(isRights(record.access) ? {rights: record.access} : {})};
}

function isRights(value: unknown): value is RecordRights {
  return typeof value === 'object' && value !== null && ['read', 'edit', 'delete', 'share', 'transfer'].every(key => typeof (value as Record<string, unknown>)[key] === 'boolean');
}

async function failure(response: Response): Promise<ObjectsApiError> {
  let body: unknown = {};
  try { body = await response.json(); } catch { /* no problem body */ }
  return problemError(response.status, body);
}

/** The error a problem body (RFC 9457) with its status describes. */
export function problemError(status: number, value: unknown): ObjectsApiError {
  const body = value !== null && typeof value === 'object' ? value as {code?: unknown; errors?: unknown} : {};
  const code = typeof body.code === 'string' ? body.code : '';
  const issues = Array.isArray(body.errors) ? body.errors.filter((issue): issue is ValidationIssue => issue !== null && typeof issue === 'object' && typeof (issue as ValidationIssue).field === 'string' && typeof (issue as ValidationIssue).code === 'string' && typeof (issue as ValidationIssue).detail === 'string') : [];
  if (status === 404) return new ObjectsApiError('missing', code);
  if (status === 403) return new ObjectsApiError('denied', code, issues);
  if (status === 400) return new ObjectsApiError('invalid', code, issues);
  if (status === 409) return new ObjectsApiError('conflict', code);
  return new ObjectsApiError('unavailable', code);
}

/** One operation's outcome in a composite: the record it made, or why it was not made. */
export type CompositeResult = {reference: string; record?: ObjectRecord; error?: ObjectsApiError};

function compositeResultsFromApi(value: unknown): CompositeResult[] {
  const results = value !== null && typeof value === 'object' ? (value as {results?: unknown}).results : undefined;
  if (!Array.isArray(results)) throw new ObjectsApiError('unavailable');
  return results.map(entry => {
    const result = entry !== null && typeof entry === 'object' ? entry as {reference?: unknown; status?: unknown; body?: unknown} : {};
    const reference = typeof result.reference === 'string' ? result.reference : '';
    const status = typeof result.status === 'number' ? result.status : 500;
    if (status < 300 && result.body !== null && typeof result.body === 'object') return {reference, record: recordFromApi(result.body as ApiRecord)};
    return {reference, error: problemError(status, result.body)};
  });
}

export function createObjectsApiClient(workspaceId: string, fetcher: typeof fetch = languageFetch): ObjectsClient {
  const workspaceBase = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}`;
  const base = `${workspaceBase}/objects`;
  const object = (apiName: string) => `${base}/${encodeURIComponent(apiName)}`;
  async function request<T>(url: string, init: RequestInit & {json?: unknown} = {}): Promise<T> {
    const {json, ...rest} = init;
    let response: Response;
    try {
      response = await fetcher(url, {...rest, credentials: 'same-origin', headers: {accept: 'application/json', ...(json === undefined ? {} : {'content-type': 'application/json'})}, body: json === undefined ? undefined : JSON.stringify(json)});
    } catch (error) {
      if (rest.signal?.aborted) throw error;
      throw new ObjectsApiError('unavailable');
    }
    if (!response.ok) throw await failure(response);
    return await response.json() as T;
  }
  return {
    async listObjects(signal) {
      const body = await request<{data: ApiObject[]; can_manage: boolean}>(base, {signal});
      return {objects: body.data.map(objectFromApi), canManage: body.can_manage === true};
    },
    async describe(apiName, signal) {
      return objectFromApi(await request<ApiObject>(object(apiName), {signal}));
    },
    async createObject(input) {
      return objectFromApi(await request<ApiObject>(base, {method: 'POST', json: input}));
    },
    async updateObject(apiName, version, changes) {
      return objectFromApi(await request<ApiObject>(object(apiName), {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async updateField(apiName, field, version, changes) {
      return fieldFromApi(await request<ApiField>(`${object(apiName)}/fields/${encodeURIComponent(field)}`, {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async createField(apiName, input) {
      return fieldFromApi(await request<ApiField>(`${object(apiName)}/fields`, {method: 'POST', json: input}));
    },
    async deleteField(apiName, field, version, signal) {
      await request<unknown>(`${object(apiName)}/fields/${encodeURIComponent(field)}?expected_version=${version}`, {method: 'DELETE', signal});
    },
    async previewFieldDeletion(apiName, field, signal) {
      const body = await request<{files?: unknown; quick_actions?: unknown} | null>(`${object(apiName)}/fields/${encodeURIComponent(field)}/delete/preview`, {signal});
      const counted = (value: unknown) => {
        if (typeof value !== 'number' || !Number.isInteger(value) || value < 0) throw new ObjectsApiError('unavailable');
        return value;
      };
      return {files: counted(body?.files), quickActions: counted(body?.quick_actions)};
    },
    async fieldPermissions(signal) {
      const body = await request<{data?: unknown}>(`${workspaceBase}/field-permissions`, {signal});
      return (Array.isArray(body.data) ? body.data : []).flatMap(entry => entry && typeof entry === 'object' && typeof (entry as {id?: unknown}).id === 'string'
        ? [{id: (entry as {id: string}).id, description: typeof (entry as {description?: unknown}).description === 'string' ? (entry as {description: string}).description : ''}]
        : []);
    },
    async permissions(apiName, signal) {
      const body = await request<{data: {role_id: string; role_name: string; access: ObjectAccess}[]}>(`${object(apiName)}/permissions`, {signal});
      return body.data.map(row => ({roleId: row.role_id, roleName: row.role_name, access: row.access}));
    },
    async setPermission(apiName, roleId, access) {
      const body = await request<{access: ObjectAccess}>(`${object(apiName)}/permissions/${encodeURIComponent(roleId)}`, {method: 'PUT', json: access});
      return body.access;
    },
    async listRecords(apiName, query, signal) {
      const params = new URLSearchParams();
      const {filters, ...rest} = query;
      for (const [key, value] of Object.entries(rest)) if (value !== undefined && value !== '') params.set(key, String(value));
      for (const [field, value] of Object.entries(filters ?? {})) params.set(`filter[${field}]`, value);
      const body = await request<{data: ApiRecord[]; next_cursor: string | null}>(`${object(apiName)}/records${params.size ? `?${params}` : ''}`, {signal});
      return {records: body.data.map(recordFromApi), nextCursor: body.next_cursor ?? null};
    },
    async getRecord(apiName, id, signal) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}`, {signal}));
    },
    async recordCall(apiName, id, signal) {
      const body = await request<{declared?: unknown; call?: unknown} | null>(`${object(apiName)}/records/${encodeURIComponent(id)}/call`, {signal, cache: 'no-store'});
      return {declared: body?.declared === true, call: recordCallFromApi(body?.call)};
    },
    async createRecord(apiName, values) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records`, {method: 'POST', json: values}));
    },
    async updateRecord(apiName, id, version, values) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}`, {method: 'PATCH', json: {...values, expected_version: version}}));
    },
    async runQuickAction(apiName, id, action, version, values) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}/quick-actions/${encodeURIComponent(action)}`, {method: 'POST', json: {expected_version: version, values}}));
    },
    async deleteRecord(apiName, id, version) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}?expected_version=${version}`, {method: 'DELETE'}));
    },
    async undeleteRecord(apiName, id, version) {
      const body = await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}/undelete?expected_version=${version}`, {method: 'POST'});
      return {...recordFromApi(body), lookupsRestored: lookupRestoreFromApi((body as Record<string, unknown>).lookups_restored)};
    },
    async listBin(query, signal) {
      const params = binParams(query);
      return binPageFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/records${params.size ? `?${params}` : ''}`, {signal}));
    },
    async binTypes(signal) {
      return binTypesFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/types`, {signal}));
    },
    async previewBinDeletion(records, signal) {
      return binPreviewFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/delete/preview`, {method: 'POST', json: {records}, signal}), records);
    },
    async deleteFromBin(records) {
      return binDeletionFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/delete`, {method: 'POST', json: {records}}), records);
    },
    async binToEmpty(signal) {
      return binToEmptyFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/empty`, {signal}));
    },
    async emptyBin(batch) {
      return binBatchFromApi(await request<unknown>(`${workspaceBase}/recycle-bin/empty`, {method: 'POST', json: batch}));
    },
    async archiveRecord(apiName, id, version) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}/archive?expected_version=${version}`, {method: 'POST'}));
    },
    async unarchiveRecord(apiName, id, version) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}/unarchive?expected_version=${version}`, {method: 'POST'}));
    },
    async getSharing(apiName, id, signal) {
      const body = await request<{owner: UserReference; version: number; access: RecordRights; shares: ApiShare[]}>(`${object(apiName)}/records/${encodeURIComponent(id)}/sharing`, {signal});
      return {owner: body.owner ?? null, version: body.version, access: body.access, shares: body.shares.map(share => ({granteeKind: share.grantee_kind, granteeId: share.grantee_id, granteeName: share.grantee_name ?? null, access: share.access, createdAt: share.created_at}))};
    },
    async relatedLists(apiName, id, signal) {
      const body = await request<{data: ApiRelated[]}>(`${object(apiName)}/records/${encodeURIComponent(id)}/related`, {signal});
      return body.data.map(relatedFromApi);
    },
    async relatedRecords(apiName, id, child, field, cursor, signal) {
      return relatedFromApi(await request<ApiRelated>(`${object(apiName)}/records/${encodeURIComponent(id)}/related/${encodeURIComponent(child)}/${encodeURIComponent(field)}?cursor=${encodeURIComponent(cursor)}`, {signal}));
    },
    async timeline(apiName, id, cursor, signal) {
      const query = cursor ? `?cursor=${encodeURIComponent(cursor)}` : '';
      return timelineFromApi(await request<Parameters<typeof timelineFromApi>[0]>(`${object(apiName)}/records/${encodeURIComponent(id)}/timeline${query}`, {signal}));
    },
    async lookupCandidates(apiName, field, search, signal, target, record) {
      const params = new URLSearchParams();
      if (target) params.set('object', target);
      if (record) params.set('record', record);
      if (search.trim()) params.set('search', search.trim());
      const query = params.toString() ? `?${params.toString()}` : '';
      const body = await request<{data: unknown[]; next_cursor: string | null}>(`${object(apiName)}/fields/${encodeURIComponent(field)}/candidates${query}`, {signal});
      return {records: linksFromApi(body.data ?? []), nextCursor: body.next_cursor ?? null};
    },
    async checkValue(apiName, field, value, signal) {
      return checkedFromApi(await request<{value?: unknown; phone?: unknown}>(`${object(apiName)}/fields/${encodeURIComponent(field)}/check`, {method: 'POST', json: {value}, signal}));
    },
    async history(apiName, id, cursor, signal) {
      const query = cursor ? `?cursor=${encodeURIComponent(cursor)}` : '';
      const body = await request<{data: ApiHistory[]; related?: Record<string, string>; next_cursor: string | null}>(`${object(apiName)}/records/${encodeURIComponent(id)}/history${query}`, {signal});
      return {
        entries: body.data.map(entry => ({id: entry.id, kind: entry.kind, field: entry.field ?? null, oldValue: entry.old_value ?? null, newValue: entry.new_value ?? null, oldUser: entry.old_user ?? null, newUser: entry.new_user ?? null, changedAt: entry.changed_at, changedBy: entry.changed_by ?? null, source: sourceFromApi(entry.source)})),
        related: body.related ?? {},
        nextCursor: body.next_cursor ?? null,
      };
    },
    async share(apiName, id, kind, granteeId, access) {
      await request<unknown>(`${object(apiName)}/records/${encodeURIComponent(id)}/sharing/${kind}/${encodeURIComponent(granteeId)}`, {method: 'PUT', json: {access}});
    },
    async unshare(apiName, id, kind, granteeId) {
      let response: Response;
      try {
        response = await fetcher(`${object(apiName)}/records/${encodeURIComponent(id)}/sharing/${kind}/${encodeURIComponent(granteeId)}`, {method: 'DELETE', credentials: 'same-origin', headers: {accept: 'application/json'}});
      } catch {
        throw new ObjectsApiError('unavailable');
      }
      if (!response.ok) throw await failure(response);
    },
    async changeOwner(apiName, id, ownerId, version) {
      return recordFromApi(await request<ApiRecord>(`${object(apiName)}/records/${encodeURIComponent(id)}/owner`, {method: 'POST', json: {owner_id: ownerId, expected_version: version}}));
    },
    async validationRules(apiName, signal) {
      const body = await request<{data: ApiRule[]}>(`${object(apiName)}/validation-rules`, {signal});
      return body.data.map(ruleFromApi);
    },
    async createValidationRule(apiName, input) {
      return ruleFromApi(await request<ApiRule>(`${object(apiName)}/validation-rules`, {method: 'POST', json: input}));
    },
    async updateValidationRule(apiName, name, version, changes) {
      return ruleFromApi(await request<ApiRule>(`${object(apiName)}/validation-rules/${encodeURIComponent(name)}`, {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async deleteValidationRule(apiName, name, version, signal) {
      await request<unknown>(`${object(apiName)}/validation-rules/${encodeURIComponent(name)}?expected_version=${version}`, {method: 'DELETE', signal});
    },
    async quickActions(apiName, signal) {
      const body = await request<{data: ApiQuickAction[]}>(`${object(apiName)}/quick-actions`, {signal});
      return body.data.map(quickActionFromApi);
    },
    async createQuickAction(apiName, input) {
      return quickActionFromApi(await request<ApiQuickAction>(`${object(apiName)}/quick-actions`, {method: 'POST', json: input}));
    },
    async updateQuickAction(apiName, name, version, changes) {
      return quickActionFromApi(await request<ApiQuickAction>(`${object(apiName)}/quick-actions/${encodeURIComponent(name)}`, {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async deleteQuickAction(apiName, name, version, signal) {
      await request<unknown>(`${object(apiName)}/quick-actions/${encodeURIComponent(name)}?expected_version=${version}`, {method: 'DELETE', signal});
    },
    async actionMessages(apiName, signal) {
      const body = await request<{data?: ApiActionMessage[]}>(`${object(apiName)}/action-messages`, {signal});
      return (Array.isArray(body.data) ? body.data : []).flatMap(item => actionMessageFromApi(item) ?? []);
    },
    async updateActionMessage(apiName, action, version, text) {
      const saved = actionMessageFromApi(await request<ApiActionMessage>(`${object(apiName)}/action-messages/${encodeURIComponent(action)}`, {method: 'PUT', json: {expected_version: version, body: text}}));
      if (!saved) throw new ObjectsApiError('unavailable');
      return saved;
    },
    async previewActionMessage(apiName, action, text, signal) {
      const answer = await request<{status?: unknown; text?: unknown}>(`${object(apiName)}/action-messages/${encodeURIComponent(action)}/preview`, {method: 'POST', json: {body: text}, signal});
      if (answer.status === 'unprepared') return null;
      if (answer.status !== 'ready' || typeof answer.text !== 'string') throw new ObjectsApiError('unavailable');
      return answer.text;
    },
    async prepareActionMessage(apiName, record, action, locale) {
      return preparedMessageFromApi(await request<unknown>(`${object(apiName)}/records/${encodeURIComponent(record)}/quick-actions/${encodeURIComponent(action)}/message?locale=${encodeURIComponent(locale)}`, {cache: 'no-store'}));
    },
    async assistantSettings(signal) {
      return assistantSettingsFromApi(await request<{enabled?: unknown; version?: unknown}>(`${base}/assistant-policy`, {signal}));
    },
    async updateAssistantSettings(version, enabled) {
      return assistantSettingsFromApi(await request<{enabled?: unknown; version?: unknown}>(`${base}/assistant-policy`, {method: 'PATCH', json: {enabled, expected_version: version}}));
    },
    async assistantPolicy(apiName, signal) {
      return assistantPolicyFromApi(await request<ApiAssistantPolicy>(`${object(apiName)}/assistant-policy`, {signal}));
    },
    async updateAssistantPolicy(apiName, version, changes) {
      return assistantPolicyFromApi(await request<ApiAssistantPolicy>(`${object(apiName)}/assistant-policy`, {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async automations(apiName, signal) {
      const body = await request<{data: ApiAutomation[]}>(`${object(apiName)}/automations`, {signal});
      return body.data.map(automationFromApi);
    },
    async createAutomation(apiName, input) {
      return automationFromApi(await request<ApiAutomation>(`${object(apiName)}/automations`, {method: 'POST', json: input}));
    },
    async updateAutomation(apiName, name, version, changes) {
      return automationFromApi(await request<ApiAutomation>(`${object(apiName)}/automations/${encodeURIComponent(name)}`, {method: 'PATCH', json: {...changes, expected_version: version}}));
    },
    async deleteAutomation(apiName, name, version, signal) {
      await request<unknown>(`${object(apiName)}/automations/${encodeURIComponent(name)}?expected_version=${version}`, {method: 'DELETE', signal});
    },
    async automationRuns(apiName, name, cursor, signal) {
      const params = new URLSearchParams({limit: '20'});
      if (cursor) params.set('cursor', cursor);
      const body = await request<{data: ApiRun[]; next_cursor: string | null}>(`${object(apiName)}/automations/${encodeURIComponent(name)}/runs?${params}`, {signal});
      return {runs: body.data.map(runFromApi), nextCursor: body.next_cursor ?? null};
    },
    async automationJobs(apiName, name, signal) {
      const body = await request<{data: ApiJob[]}>(`${object(apiName)}/automations/${encodeURIComponent(name)}/jobs?limit=20`, {signal});
      return body.data.map(jobFromApi);
    },
    async changeAutomationJob(apiName, name, id, change) {
      return jobFromApi(await request<ApiJob>(`${object(apiName)}/automations/${encodeURIComponent(name)}/jobs/${encodeURIComponent(id)}/${change}`, {method: 'POST'}));
    },
    async search(q, options = {}, signal) {
      const params = new URLSearchParams({q});
      if (options.object) params.set('object', options.object);
      if (options.limit !== undefined) params.set('limit', String(options.limit));
      const body = await request<{data: {object: string; label: string; plural_label: string; records: SearchHit[]; has_more: boolean}[]}>(`${workspaceBase}/search?${params}`, {signal});
      return body.data.map(group => ({object: group.object, label: group.label, pluralLabel: group.plural_label, records: group.records.map(hit => ({id: hit.id, name: hit.name, fields: hit.fields ?? {}})), hasMore: group.has_more === true}));
    },
    async listReports(signal) {
      const body = await request<{data: ApiReport[]; can_manage: boolean}>(`${workspaceBase}/reports`, {signal});
      return {reports: body.data.map(reportFromApi), canManage: body.can_manage === true};
    },
    async runReport(id, options = {}, signal) {
      const params = new URLSearchParams();
      if (options.cursor) params.set('cursor', options.cursor);
      const search = params.size ? `?${params}` : '';
      const body = await request<ApiReport & {result: {object: string; columns: QueryColumn[]; data: Record<string, unknown>[]; next_cursor: string | null}}>(`${workspaceBase}/reports/${encodeURIComponent(id)}${search}`, {signal});
      return {report: reportFromApi(body), result: {object: body.result.object, columns: body.result.columns, rows: body.result.data, nextCursor: body.result.next_cursor ?? null}};
    },
    async createReport(input) {
      return reportFromApi(await request<ApiReport>(`${workspaceBase}/reports`, {method: 'POST', json: input}));
    },
    async updateReport(id, version, changes) {
      return reportFromApi(await request<ApiReport>(`${workspaceBase}/reports/${encodeURIComponent(id)}`, {method: 'PATCH', json: {expected_version: version, ...changes}}));
    },
    async deleteReport(id, version) {
      await request<unknown>(`${workspaceBase}/reports/${encodeURIComponent(id)}?expected_version=${version}`, {method: 'DELETE'});
    },
    async query(q, options = {}, signal) {
      const params = new URLSearchParams({q});
      if (options.cursor) params.set('cursor', options.cursor);
      if (options.pageSize !== undefined) params.set('page_size', String(options.pageSize));
      if (options.includeDeleted) params.set('include_deleted', 'true');
      if (options.includeArchived) params.set('include_archived', 'true');
      const body = await request<{object: string; columns: QueryColumn[]; data: Record<string, unknown>[]; next_cursor: string | null}>(`${workspaceBase}/query?${params}`, {signal});
      return {object: body.object, columns: body.columns, rows: body.data, nextCursor: body.next_cursor ?? null};
    },
    async members(signal) {
      const body = await request<{data: {id: string; name: string; manager_id: string | null}[]; can_manage: boolean}>(`${workspaceBase}/users`, {signal});
      return {members: body.data.map(member => ({id: member.id, name: member.name, managerId: member.manager_id ?? null})), canManage: body.can_manage === true};
    },
    async roles(signal) {
      const body = await request<{data: Role[]}>(`${workspaceBase}/roles`, {signal});
      return body.data;
    },
    async setManager(userId, managerId) {
      await request<unknown>(`${workspaceBase}/users/${encodeURIComponent(userId)}/manager`, {method: 'PUT', json: {manager_id: managerId}});
    },
    async composite(operations) {
      return compositeResultsFromApi(await request<unknown>(`${workspaceBase}/composite`, {method: 'POST', json: {all_or_none: true, operations}}));
    },
  };
}

const fullAccess: ObjectAccess = {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true};
const fixtureUser = {id: 'usr-hannah', name: 'Hannah Okafor'};

function field(apiName: string, label: string, type: FieldType, extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

/** An in-memory engine with one Projects object, for tests and offline previews. */
export function createFixtureObjectsClient(options: {timelines?: Record<string, FixtureTimelineSource>} = {}): ObjectsClient {
  const timelines = options.timelines ?? {};
  const reports: Report[] = [];
  const objects: ObjectDescription[] = [{
    apiName: 'custom:project', label: 'Project', pluralLabel: 'Projects', description: 'Client engagements', origin: 'workspace', keyPrefix: '000', nameLabel: 'Project name', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: true, notesEnabled: true, pathField: 'custom:status', version: 1, access: fullAccess,
    fields: [
      field('custom:status', 'Status', 'picklist', {indexed: true, trackHistory: true, options: [{value: 'open', label: 'Open', active: true, default: true, outcome: 'open', weight: 20}, {value: 'won', label: 'Won', active: true, default: false, outcome: 'positive', weight: 100}]}),
      field('custom:code', 'Code', 'text', {unique: true, indexed: true}),
      field('custom:budget', 'Budget', 'currency'),
      field('custom:starts_on', 'Starts on', 'date'),
    ],
  }];
  const records: Record<string, ObjectRecord[]> = {'custom:project': [
    {id: '0000000000000001', name: 'Apollo', owner: fixtureUser, createdAt: '2026-09-01T09:00:00Z', createdBy: fixtureUser, updatedAt: '2026-09-02T09:00:00Z', updatedBy: fixtureUser, version: 1, isDeleted: false, archivedAt: null, values: {'custom:status': 'open', 'custom:code': 'AP-1', 'custom:budget': 1250.5, 'custom:starts_on': '2026-11-02'}, related: {}},
    {id: '0000000000000002', name: 'Gemini', owner: fixtureUser, createdAt: '2026-09-03T09:00:00Z', createdBy: fixtureUser, updatedAt: '2026-09-03T09:00:00Z', updatedBy: fixtureUser, version: 1, isDeleted: false, archivedAt: null, values: {'custom:status': 'won', 'custom:code': 'GE-1'}, related: {}},
  ]};
  let sequence = 3;
  const members: Member[] = [{id: 'usr-hannah', name: 'Hannah Okafor', managerId: null}, {id: 'usr-morgan', name: 'Morgan Lee', managerId: 'usr-hannah'}];
  const shares: Record<string, RecordShare[]> = {};
  const rules: Record<string, ValidationRule[]> = {};
  const automations: Record<string, Automation[]> = {};
  const quickActions: Record<string, QuickAction[]> = {};
  let assistant: AssistantSettings = {enabled: false, version: 0};
  const policies: Record<string, AssistantPolicy> = {};
  const offPolicy = (apiName: string): AssistantPolicy => ({object: apiName, exposed: false, writable: false, indexable: false, excludedFields: [], offeredActions: [], version: 0});
  const byPosition = (left: QuickAction, right: QuickAction) => left.position - right.position || left.name.localeCompare(right.name);
  const fullRights: RecordRights = {read: true, edit: true, delete: true, share: true, transfer: true};
  const find = (apiName: string) => {
    const object = objects.find(item => item.apiName === apiName);
    if (!object) throw new ObjectsApiError('missing');
    return object;
  };
  const binFate = ({object, id, version}: BinChoice): BinFate => {
    const found = (records[object] ?? []).find(item => item.id === id);
    const code = !found ? 'resource.unavailable' : !found.isDeleted ? 'recycle_bin.restored' : found.version !== version ? 'records.version_conflict' : null;
    return code === null ? {id, linked: 0, code} : {id, linked: 0, code};
  };
  const record = (apiName: string, id: string) => {
    const found = (records[apiName] ?? []).find(item => item.id === id);
    if (!found) throw new ObjectsApiError('missing');
    return found;
  };
  const stamp = (target: ObjectRecord, changes: Partial<ObjectRecord>) => Object.assign(target, changes, {version: target.version + 1, updatedAt: new Date().toISOString(), updatedBy: fixtureUser});
  return {
    async listObjects() { return {objects: objects.map(({fields: _, ...summary}) => summary), canManage: true}; },
    async describe(apiName) { return structuredClone(find(apiName)); },
    async createObject(input) {
      const apiName = `custom:${input.name}`;
      if (objects.some(item => item.apiName === apiName)) throw new ObjectsApiError('conflict', 'objects.duplicate_api_name');
      const created: ObjectDescription = {apiName, label: input.label, pluralLabel: input.plural_label, description: input.description ?? null, origin: 'workspace', keyPrefix: String(objects.length).padStart(3, '0'), nameLabel: input.name_label ?? `${input.label} name`, inNavigation: input.in_navigation ?? true, sharingModel: input.sharing_model ?? 'read_write', grantHierarchy: input.grant_hierarchy ?? true, trackHistory: input.track_history ?? false, notesEnabled: input.notes_enabled ?? true, pathField: null, version: 1, access: fullAccess, fields: []};
      objects.push(created);
      records[apiName] = [];
      return structuredClone(created);
    },
    async updateObject(apiName, version, changes) {
      const object = find(apiName);
      if (object.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      if (changes.path_field) {
        const path = object.fields.find(item => item.apiName === changes.path_field);
        if (!path || path.type !== 'picklist') throw new ObjectsApiError('invalid', 'objects.path_field_invalid');
      }
      if (changes.calendar_start !== undefined || changes.calendar_end !== undefined) {
        // As the server checks them (ADR 0041 §4): a date or date-time start, an end of its type, and clearing the start clears the end.
        const start = changes.calendar_start === undefined ? object.calendarStart ?? null : changes.calendar_start;
        const end = start === null ? (changes.calendar_end ? changes.calendar_end : null) : changes.calendar_end === undefined ? object.calendarEnd ?? null : changes.calendar_end;
        const startField = start === null ? undefined : object.fields.find(item => item.apiName === start);
        if (start !== null && (!startField || (startField.type !== 'date' && startField.type !== 'date_time'))) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'calendar_start', code: 'objects.calendar_field_invalid', detail: 'the calendar start must be one of the object\'s active date or date-time fields'}]);
        const endField = end === null ? undefined : object.fields.find(item => item.apiName === end);
        if (end !== null && (!startField || !endField || endField.type !== startField.type || end === start)) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'calendar_end', code: 'objects.calendar_field_invalid', detail: 'the calendar end must be another of the object\'s active fields of the start\'s type'}]);
        Object.assign(object, {calendarStart: start ?? undefined, calendarEnd: end ?? undefined});
      }
      Object.assign(object, {version: object.version + 1}, changes.path_field === undefined ? {} : {pathField: changes.path_field}, changes.track_history === undefined ? {} : {trackHistory: changes.track_history}, changes.notes_enabled === undefined ? {} : {notesEnabled: changes.notes_enabled}, changes.sharing_model ? {sharingModel: changes.sharing_model} : {}, changes.grant_hierarchy === undefined ? {} : {grantHierarchy: changes.grant_hierarchy}, changes.in_navigation === undefined ? {} : {inNavigation: changes.in_navigation});
      return structuredClone(object);
    },
    async createField(apiName, input) {
      const object = find(apiName);
      const created = field(`custom:${input.name}`, input.label, input.field_type, {required: (input.required ?? false) || input.field_type === 'master_detail', unique: input.unique ?? false, indexed: input.indexed ?? false, options: (input.options ?? []).map(option => ({value: option.value, label: option.label, active: true, default: option.default ?? false})), referenceObject: input.reference_object ?? null, referenceObjects: input.field_type === 'related_to' ? input.reference_objects ?? [] : null, deleteBehaviour: input.field_type === 'lookup' || input.field_type === 'related_to' ? input.delete_behaviour ?? 'clear' : null, hierarchy: input.field_type === 'lookup' && input.hierarchy === true, shownFor: input.shown_for ?? null, lookupFilter: input.lookup_filter ?? null, readPermission: input.read_permission ?? null, writePermission: input.write_permission ?? null, rollup: input.rollup ? {...input.rollup, field: input.rollup.field ?? null} : null, formulaType: input.field_type === 'rollup' ? 'number' : input.formula_type ?? null});
      object.fields.push(created);
      return structuredClone(created);
    },
    async deleteField(apiName, fieldName) {
      const object = find(apiName);
      object.fields = object.fields.filter(item => item.apiName !== fieldName);
    },
    async previewFieldDeletion() { return {files: 0, quickActions: 0}; },
    async fieldPermissions() {
      return [{id: 'objects.manage', description: 'Manage objects and fields'}, {id: 'projects.budget.read', description: 'Read project budgets'}, {id: 'projects.budget.write', description: 'Change project budgets'}];
    },
    async permissions() { return [{roleId: 'role-admin', roleName: 'Administrator', access: fullAccess}, {roleId: 'role-viewer', roleName: 'Viewer', access: noAccess}]; },
    async setPermission(_apiName, _roleId, access) { return access; },
    async listRecords(apiName, query) {
      find(apiName);
      const search = query.search?.toLowerCase() ?? '';
      const status = query.status ?? 'active';
      const shown = (item: ObjectRecord) => status === 'deleted' ? item.isDeleted : !item.isDeleted && (status === 'all' || (status === 'archived') === (item.archivedAt !== null));
      const filters = Object.entries(query.filters ?? {});
      const matching = (records[apiName] ?? []).filter(item => shown(item) && item.name.toLowerCase().includes(search) && filters.every(([field, value]) => item.values[field] === value));
      // Cursor paging over the fixture's records, so boards and lists can be tested past one page.
      const start = query.cursor ? Number(query.cursor) : 0;
      const limit = query.limit ?? matching.length;
      const end = start + limit;
      return {records: structuredClone(matching.slice(start, end)), nextCursor: end < matching.length ? String(end) : null};
    },
    async getRecord(apiName, id) {
      const found = record(apiName, id);
      if (found.isDeleted) throw new ObjectsApiError('missing');
      return {...structuredClone(found), rights: fullRights};
    },
    async createRecord(apiName, values) {
      const object = find(apiName);
      const {name, ...rest} = values;
      if (typeof name !== 'string' || !name.trim()) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'name', code: 'records.name_required', detail: 'enter a name'}]);
      const defaults = Object.fromEntries(object.fields.flatMap(item => item.options.filter(option => option.default).map(option => [item.apiName, option.value])));
      const created: ObjectRecord = {id: `${object.keyPrefix}${String(sequence++).padStart(13, '0')}`, name: name.trim(), owner: fixtureUser, createdAt: new Date().toISOString(), createdBy: fixtureUser, updatedAt: new Date().toISOString(), updatedBy: fixtureUser, version: 1, isDeleted: false, archivedAt: null, values: {...defaults, ...Object.fromEntries(Object.entries(rest).filter(([, value]) => value !== null))}, related: {}};
      (records[apiName] ??= []).push(created);
      return structuredClone(created);
    },
    async runQuickAction(apiName, id, name, version, values) {
      const action = (quickActions[apiName] ?? []).find(item => item.name === name && item.kind === 'update');
      if (!action) throw new ObjectsApiError('missing');
      const found = record(apiName, id);
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      if (!offeredOn(action, found)) throw new ObjectsApiError('conflict', 'quick_actions.not_offered');
      const extra = Object.keys(values).filter(field => !action.fields.includes(field) || Object.prototype.hasOwnProperty.call(action.presets, field));
      if (extra.length) throw new ObjectsApiError('invalid', 'validation.failed', extra.map(field => ({field, code: 'quick_actions.field_not_in_action', detail: `${name} does not ask for ${field}`})));
      return this.updateRecord(apiName, id, version, {...values, ...action.presets});
    },
    async updateRecord(apiName, id, version, values) {
      const found = record(apiName, id);
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      const {name, notes, ...rest} = values;
      // Notes (ADR 0051 §4) are kept on the record like the name, within the long-text limit.
      if (typeof notes === 'string' && [...notes.trim()].length > 32_768) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'notes', code: 'records.value_too_long', detail: 'use at most 32768 characters'}]);
      const next = {...found.values};
      for (const [key, value] of Object.entries(rest)) {
        if (value === null) delete next[key];
        else next[key] = value;
      }
      stamp(found, {name: typeof name === 'string' ? name : found.name, values: next, ...(notes === undefined ? {} : {notes: typeof notes === 'string' && notes.trim() ? notes.trim() : null})});
      return structuredClone(found);
    },
    async deleteRecord(apiName, id, version) {
      const found = record(apiName, id);
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      stamp(found, {isDeleted: true});
      return structuredClone(found);
    },
    async undeleteRecord(apiName, id, version) {
      const found = record(apiName, id);
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      stamp(found, {isDeleted: false});
      return {...structuredClone(found), lookupsRestored: {restored: 0, skipped: 0}};
    },
    async listBin(query) {
      if (query.type) find(query.type);
      const term = query.search?.toLowerCase() ?? '';
      const rows = objects.filter(object => !query.type || object.apiName === query.type).flatMap(object => (records[object.apiName] ?? []).filter(item => item.isDeleted && item.name.toLowerCase().includes(term)).map((item): BinRow => ({id: item.id, object: object.apiName, label: object.label, name: item.name, version: item.version, deletedAt: item.updatedAt, deletedBy: fixtureUser, keptUntil: new Date(Date.parse(item.updatedAt) + RECYCLE_BIN_RETENTION_DAYS * 86_400_000).toISOString(), keptReason: null, canRestore: true, linked: 0, belongsTo: null})));
      const by = (row: BinRow) => query.sort === 'name' ? row.name : row.deletedAt;
      return {rows: rows.sort((one, other) => (query.sort === 'name' || query.sort === 'deleted_at' ? 1 : -1) * by(one).localeCompare(by(other))), nextCursor: null};
    },
    async binTypes() {
      return objects.filter(object => (records[object.apiName] ?? []).some(item => item.isDeleted)).map(({apiName, label, pluralLabel}) => ({object: apiName, label, pluralLabel}));
    },
    async previewBinDeletion(chosen) {
      return {fates: chosen.map(binFate), linked: 0};
    },
    async deleteFromBin(chosen) {
      const fates = chosen.map(item => {
        const fate = binFate(item);
        if (fate.code === null) records[item.object] = (records[item.object] ?? []).filter(found => found.id !== item.id);
        return fate;
      });
      return {fates, deleted: fates.filter(fate => fate.code === null).length};
    },
    async binToEmpty() {
      return {cutoff: new Date().toISOString(), fingerprint: 'sample', count: Object.values(records).flat().filter(item => item.isDeleted).length, linked: 0, unrestorable: 0, staying: 0};
    },
    async emptyBin({count}) {
      if (count !== Object.values(records).flat().filter(item => item.isDeleted).length) throw new ObjectsApiError('conflict', 'recycle_bin.changed');
      for (const name of Object.keys(records)) records[name] = (records[name] ?? []).filter(item => !item.isDeleted);
      return {deleted: count, featureOff: 0, remaining: 0, nextCursor: null};
    },
    async archiveRecord(apiName, id, version) {
      const found = record(apiName, id);
      if (found.isDeleted) throw new ObjectsApiError('conflict', 'records.deleted');
      if (found.archivedAt !== null) throw new ObjectsApiError('conflict', 'records.already_archived');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      stamp(found, {archivedAt: new Date().toISOString()});
      return structuredClone(found);
    },
    async unarchiveRecord(apiName, id, version) {
      const found = record(apiName, id);
      if (found.isDeleted) throw new ObjectsApiError('conflict', 'records.deleted');
      if (found.archivedAt === null) throw new ObjectsApiError('conflict', 'records.not_archived');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      stamp(found, {archivedAt: null});
      return structuredClone(found);
    },
    async updateField(apiName, fieldName, version, changes) {
      const target = find(apiName).fields.find(item => item.apiName === fieldName);
      if (!target) throw new ObjectsApiError('missing');
      if (target.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      Object.assign(target, {version: target.version + 1}, changes.track_history === undefined ? {} : {trackHistory: changes.track_history}, changes.label ? {label: changes.label} : {}, changes.required === undefined ? {} : {required: changes.required}, changes.lookup_filter === undefined ? {} : {lookupFilter: changes.lookup_filter}, changes.reference_objects === undefined ? {} : {referenceObjects: changes.reference_objects}, changes.read_permission === undefined ? {} : {readPermission: changes.read_permission}, changes.write_permission === undefined ? {} : {writePermission: changes.write_permission}, changes.options === undefined ? {} : {options: structuredClone(changes.options)});
      return structuredClone(target);
    },
    async relatedLists(apiName, id) {
      record(apiName, id);
      return objects.flatMap(child => child.fields.filter(item => referenceTargets(item).includes(apiName)).map(item => {
        const pointing = (records[child.apiName] ?? []).filter(row => !row.isDeleted && row.archivedAt === null && row.values[item.apiName] === id).sort((a, b) => a.name.localeCompare(b.name));
        return {object: child.apiName, objectLabel: child.label, objectPluralLabel: child.pluralLabel, field: item.apiName, fieldLabel: item.label, masterDetail: item.type === 'master_detail', records: pointing.map(row => ({id: row.id, name: row.name})), nextCursor: null};
      }));
    },
    async relatedRecords(apiName, id, child, field) {
      const list = (await this.relatedLists(apiName, id)).find(item => item.object === child && item.field === field);
      if (!list) throw new ObjectsApiError('missing');
      return list;
    },
    async timeline(apiName, id, cursor) {
      record(apiName, id);
      const today = new Date().toISOString().slice(0, 10);
      const sources = Object.entries(timelines).flatMap(([source, declared]) => {
        const described = objects.find(item => item.apiName === source);
        if (!described) return [];
        const through = declared.through.filter(name => (records[source] ?? []).some(row => row.values[name] === id) || described.fields.some(item => item.apiName === name && referenceTargets(item).includes(apiName)));
        return through.length ? [{source: described, declared, through}] : [];
      });
      const items = sources.flatMap(({source, declared, through}) => (records[source.apiName] ?? []).filter(row => !row.isDeleted && through.some(name => row.values[name] === id)).map(row => {
        const raw = row.values[declared.date];
        const date = typeof raw === 'string' ? raw : null;
        const open = declared.open === 'upcoming' ? date !== null && date.slice(0, 10) >= today : declared.open ? row.values[declared.open.field] === declared.open.equals : false;
        const dateField = source.fields.find(item => item.apiName === declared.date);
        const details = source.fields.filter(item => item.type === 'picklist').slice(0, 3).flatMap(item => typeof row.values[item.apiName] === 'string' ? [{field: item.apiName, label: item.label, value: formatValue(item, row.values[item.apiName])}] : []);
        const item: TimelineItem = {object: source.apiName, objectLabel: source.label, id: row.id, name: row.name, date, dateField: declared.date, dateType: dateField?.type === 'date_time' ? 'date_time' : 'date', createdAt: row.createdAt, open, through: through.find(name => row.values[name] === id) ?? through[0] ?? '', details};
        return item;
      }));
      const when = (item: TimelineItem) => item.date ?? item.createdAt ?? '';
      const open = items.filter(item => item.open).sort((left, right) => Number(left.date === null) - Number(right.date === null) || when(left).localeCompare(when(right)));
      const past = items.filter(item => !item.open).sort((left, right) => when(right).localeCompare(when(left)));
      const offset = cursor ? Number(cursor) : 0;
      const page = past.slice(offset, offset + 20);
      const actions = sources.length ? (quickActions[apiName] ?? []).filter(action => action.kind === 'create' && action.targetObject !== null && action.targetObject in timelines).sort(byPosition).map(action => action.name) : [];
      return {sources: sources.length, open: cursor ? [] : open.slice(0, 50), openMore: !cursor && open.length > 50, past: page, nextCursor: offset + 20 < past.length ? String(offset + 20) : null, actions};
    },
    async lookupCandidates(apiName, fieldName, search, _signal, object) {
      const found = find(apiName).fields.find(item => item.apiName === fieldName);
      const targets = found ? referenceTargets(found) : [];
      const target = found?.type === 'related_to' ? object : targets[0];
      if (!found || !target) throw new ObjectsApiError('missing');
      if (!targets.includes(target)) throw new ObjectsApiError('invalid', 'records.reference_object_not_allowed');
      const term = search.trim().toLowerCase();
      const matching = (records[target] ?? []).filter(row => !row.isDeleted && row.archivedAt === null && row.name.toLowerCase().includes(term)).sort((a, b) => a.name.localeCompare(b.name));
      return {records: matching.map(row => ({id: row.id, name: row.name})), nextCursor: null};
    },
    // A light imitation of the server's check, for the fixture's own fields: a phone number of nine digits is read as
    // Portuguese (9… a mobile, 2… a landline), one with its `+` code is taken as typed; emails need an @ and a dot,
    // web addresses http(s)://. Other values come back trimmed. It knows no numbering plan beyond that.
    async checkValue(apiName, fieldName, value) {
      const found = find(apiName).fields.find(item => item.apiName === fieldName);
      if (!found) throw new ObjectsApiError('invalid', 'validation.failed', [{field: fieldName, code: 'records.field_unknown', detail: 'this object has no such field'}]);
      const text = typeof value === 'string' ? value.trim() : value;
      if (text === '' || text === null) return {value: null, phone: null};
      const refuse = (code: string, detail: string) => new ObjectsApiError('invalid', 'validation.failed', [{field: fieldName, code, detail}]);
      if (found.type === 'phone') {
        const digits = String(text).replace(/\D/g, '');
        if (String(text).startsWith('+') && digits.length >= 8 && digits.length <= 15) return {value: `+${digits}`, phone: {kind: 'other', country: null}};
        if (digits.length !== 9) throw refuse('records.phone_invalid', 'enter a phone number that exists in its country, such as 912 345 678 or +44 20 7946 0958');
        const kind: PhoneKind = digits.startsWith('9') ? 'mobile' : digits.startsWith('2') ? 'landline' : 'other';
        return {value: `+351 ${digits.slice(0, 3)} ${digits.slice(3, 6)} ${digits.slice(6)}`, phone: {kind, country: 'PT'}};
      }
      if (found.type === 'email' && !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(String(text))) throw refuse('records.email_invalid', 'enter an email address such as name@example.com');
      if (found.type === 'url' && !/^https?:\/\/\S+$/i.test(String(text))) throw refuse('records.url_invalid', 'enter a web address starting with https:// or http://');
      return {value: text, phone: null};
    },
    async history(apiName, id) {
      const found = record(apiName, id);
      return {entries: [
        {id: 'h2', kind: 'changed', field: 'custom:status', oldValue: 'open', newValue: 'won', oldUser: null, newUser: null, changedAt: found.updatedAt, changedBy: found.updatedBy, source: {kind: 'device', detail: '018f0000-0000-7000-8000-00000000d001'}},
        {id: 'h1', kind: 'created', field: null, oldValue: null, newValue: null, oldUser: null, newUser: null, changedAt: found.createdAt, changedBy: found.createdBy, source: {kind: 'web', detail: null}},
      ], related: {}, nextCursor: null};
    },
    async getSharing(apiName, id) {
      const found = record(apiName, id);
      return {owner: found.owner, version: found.version, access: fullRights, shares: structuredClone(shares[id] ?? [])};
    },
    async share(apiName, id, kind, granteeId, access) {
      record(apiName, id);
      const name = kind === 'user' ? members.find(member => member.id === granteeId)?.name ?? null : granteeId === 'role-viewer' ? 'Viewer' : 'Administrator';
      shares[id] = [...(shares[id] ?? []).filter(share => share.granteeId !== granteeId), {granteeKind: kind, granteeId, granteeName: name, access, createdAt: new Date().toISOString()}];
    },
    async unshare(apiName, id, _kind, granteeId) {
      record(apiName, id);
      shares[id] = (shares[id] ?? []).filter(share => share.granteeId !== granteeId);
    },
    async changeOwner(apiName, id, ownerId, version) {
      const found = record(apiName, id);
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      const owner = members.find(member => member.id === ownerId);
      if (!owner) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'owner_id', code: 'records.owner_unknown', detail: 'choose a member of this workspace'}]);
      stamp(found, {owner: {id: owner.id, name: owner.name}});
      delete shares[id];
      return structuredClone(found);
    },
    async validationRules(apiName) { find(apiName); return structuredClone(rules[apiName] ?? []); },
    async createValidationRule(apiName, input) {
      find(apiName);
      const list = rules[apiName] ??= [];
      if (list.some(rule => rule.name === input.name)) throw new ObjectsApiError('conflict', 'rules.duplicate_name');
      const created: ValidationRule = {name: input.name, description: input.description ?? null, condition: input.condition, message: input.message, errorField: input.error_field ?? null, active: input.active ?? true, version: 1};
      list.push(created);
      return structuredClone(created);
    },
    async updateValidationRule(apiName, name, version, changes) {
      const rule = (rules[apiName] ?? []).find(item => item.name === name);
      if (!rule) throw new ObjectsApiError('missing');
      if (rule.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      Object.assign(rule, {
        ...(changes.description !== undefined ? {description: changes.description} : {}),
        ...(changes.condition !== undefined ? {condition: changes.condition} : {}),
        ...(changes.message !== undefined ? {message: changes.message} : {}),
        ...(changes.error_field !== undefined ? {errorField: changes.error_field} : {}),
        ...(changes.active !== undefined ? {active: changes.active} : {}),
        version: rule.version + 1,
      });
      return structuredClone(rule);
    },
    async deleteValidationRule(apiName, name) { rules[apiName] = (rules[apiName] ?? []).filter(rule => rule.name !== name); },
    async assistantSettings() { return {...assistant}; },
    async updateAssistantSettings(version, enabled) {
      if (assistant.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      assistant = {enabled, version: version + 1};
      return {...assistant};
    },
    async assistantPolicy(apiName) {
      find(apiName);
      return structuredClone(policies[apiName] ?? offPolicy(apiName));
    },
    async updateAssistantPolicy(apiName, version, changes) {
      const object = find(apiName);
      const current = policies[apiName] ?? offPolicy(apiName);
      if (current.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      const next: AssistantPolicy = {
        ...current,
        ...(changes.exposed !== undefined ? {exposed: changes.exposed} : {}),
        ...(changes.writable !== undefined ? {writable: changes.writable} : {}),
        ...(changes.indexable !== undefined ? {indexable: changes.indexable} : {}),
        ...(changes.excluded_fields !== undefined ? {excludedFields: [...changes.excluded_fields]} : {}),
        ...(changes.offered_actions !== undefined ? {offeredActions: [...changes.offered_actions]} : {}),
        version: version + 1,
      };
      const issues: ValidationIssue[] = [];
      for (const setting of ['writable', 'indexable'] as const) if (next[setting] && !next.exposed) issues.push({field: setting, code: 'assistant_policy.requires_exposed', detail: `expose ${object.label} to assistants first`});
      for (const apiName of next.excludedFields) if (apiName !== 'name' && !object.fields.some(item => item.apiName === apiName)) issues.push({field: `excluded_fields.${apiName}`, code: 'assistant_policy.field_unknown', detail: `${object.apiName} has no field ${apiName}`});
      for (const name of next.offeredActions) {
        const action = (quickActions[apiName] ?? []).find(item => item.name === name);
        if (!action) { issues.push({field: `offered_actions.${name}`, code: 'assistant_policy.action_unknown', detail: `${object.apiName} has no quick action ${name}`}); continue; }
        if (!next.exposed) { issues.push({field: `offered_actions.${name}`, code: 'assistant_policy.requires_exposed', detail: `expose ${object.label} to assistants first`}); continue; }
        const writes = action.kind === 'update' ? next : action.targetObject === apiName ? next : policies[action.targetObject ?? ''];
        if (!writes?.writable) issues.push({field: `offered_actions.${name}`, code: 'assistant_policy.action_not_writable', detail: 'let assistants write that object first'});
      }
      if (issues.length) throw new ObjectsApiError('invalid', 'validation.failed', issues);
      policies[apiName] = next;
      return structuredClone(next);
    },
    async quickActions(apiName) { find(apiName); return structuredClone(quickActions[apiName] ?? []); },
    async createQuickAction(apiName, input) {
      find(apiName);
      const list = quickActions[apiName] ??= [];
      if (list.length >= quickActionsMax) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'name', code: 'quick_actions.limit_reached', detail: `an object can have at most ${quickActionsMax} quick actions`}]);
      if (list.some(item => item.name === input.name)) throw new ObjectsApiError('conflict', 'quick_actions.duplicate_name');
      const issues: ValidationIssue[] = [];
      if (!input.fields?.length && !(input.kind === 'update' && Object.keys(input.presets ?? {}).length)) issues.push({field: 'fields', code: 'quick_actions.fields_invalid', detail: 'choose 1 to 20 fields, or none for an update action with presets'});
      if (input.kind === 'create' && (!input.target_object || !input.target_field)) issues.push({field: 'target_object', code: 'quick_actions.target_required', detail: 'choose the object a create action makes records of'});
      if (input.kind === 'update' && (input.target_object || input.target_field)) issues.push({field: 'target_object', code: 'quick_actions.target_not_allowed', detail: 'only create actions have a target'});
      if (issues.length) throw new ObjectsApiError('invalid', 'validation.failed', issues);
      const position = input.position ?? list.reduce((last, item) => Math.max(last, item.position + 1), 0);
      const created: QuickAction = {name: input.name, label: input.label, kind: input.kind, position, targetObject: input.target_object ?? null, targetField: input.target_field ?? null, fields: [...(input.fields ?? [])], presets: structuredClone(input.presets ?? {}), version: 1, offeredWhen: input.offered_when ? structuredClone(input.offered_when) : null, ownerPlugin: null, confirm: false};
      list.push(created);
      list.sort(byPosition);
      return structuredClone(created);
    },
    async updateQuickAction(apiName, name, version, changes) {
      const list = quickActions[apiName] ?? [];
      const found = list.find(item => item.name === name);
      if (!found) throw new ObjectsApiError('missing');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      Object.assign(found, {
        ...(changes.label !== undefined ? {label: changes.label} : {}),
        ...(changes.position !== undefined ? {position: changes.position} : {}),
        ...(changes.fields !== undefined ? {fields: [...changes.fields]} : {}),
        ...(changes.presets !== undefined ? {presets: structuredClone(changes.presets)} : {}),
        version: found.version + 1,
      });
      list.sort(byPosition);
      return structuredClone(found);
    },
    async deleteQuickAction(apiName, name, version) {
      const found = (quickActions[apiName] ?? []).find(item => item.name === name);
      if (!found) throw new ObjectsApiError('missing');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      quickActions[apiName] = (quickActions[apiName] ?? []).filter(item => item.name !== name);
    },
    async automations(apiName) { find(apiName); return structuredClone(automations[apiName] ?? []); },
    async createAutomation(apiName, input) {
      find(apiName);
      const list = automations[apiName] ??= [];
      if (list.some(item => item.name === input.name)) throw new ObjectsApiError('conflict', 'automations.duplicate_name');
      const created: Automation = {name: input.name, description: input.description?.trim() || null, trigger: input.trigger, timing: input.timing, condition: input.condition?.trim() || null, actions: structuredClone(input.actions), schedule: input.schedule ?? null, active: input.active ?? true, version: 1};
      list.push(created);
      list.sort((left, right) => left.name.localeCompare(right.name));
      return structuredClone(created);
    },
    async updateAutomation(apiName, name, version, changes) {
      const found = (automations[apiName] ?? []).find(item => item.name === name);
      if (!found) throw new ObjectsApiError('missing');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      Object.assign(found, {
        ...(changes.description !== undefined ? {description: changes.description.trim() || null} : {}),
        ...(changes.trigger !== undefined ? {trigger: changes.trigger} : {}),
        ...(changes.condition !== undefined ? {condition: changes.condition.trim() || null} : {}),
        ...(changes.actions !== undefined ? {actions: structuredClone(changes.actions)} : {}),
        ...(changes.schedule !== undefined ? {schedule: changes.schedule} : {}),
        ...(changes.active !== undefined ? {active: changes.active} : {}),
        version: found.version + 1,
      });
      return structuredClone(found);
    },
    async deleteAutomation(apiName, name) { automations[apiName] = (automations[apiName] ?? []).filter(item => item.name !== name); },
    async automationRuns(apiName, name) {
      if (!(automations[apiName] ?? []).some(item => item.name === name)) throw new ObjectsApiError('missing');
      return {runs: [], nextCursor: null};
    },
    async automationJobs(apiName, name) {
      if (!(automations[apiName] ?? []).some(item => item.name === name)) throw new ObjectsApiError('missing');
      return [];
    },
    async changeAutomationJob() { throw new ObjectsApiError('missing'); },
    async search(q, options = {}) {
      const terms = q.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      if (terms.join('').length < 2) throw new ObjectsApiError('invalid', 'search.too_short');
      const limit = options.limit ?? 5;
      return objects.filter(object => !options.object || object.apiName === options.object).flatMap(object => {
        const matches = (records[object.apiName] ?? []).filter(item => !item.isDeleted && item.archivedAt === null && terms.every(term => item.name.toLowerCase().split(/[^\p{L}\p{N}]+/u).some(word => word.startsWith(term))));
        return matches.length ? [{object: object.apiName, label: object.label, pluralLabel: object.pluralLabel, records: matches.slice(0, limit).map(item => ({id: item.id, name: item.name, fields: {}})), hasMore: matches.length > limit}] : [];
      });
    },
    async query() { throw new ObjectsApiError('unavailable'); },
    async listReports() { return {reports: structuredClone(reports), canManage: true}; },
    async runReport(id) {
      const report = reports.find(item => item.id === id);
      if (!report) throw new ObjectsApiError('missing');
      return {report: structuredClone(report), result: {object: 'custom:project', columns: [], rows: [], nextCursor: null}};
    },
    async createReport(input) {
      const created: Report = {id: `report-${reports.length + 1}`, name: input.name.trim(), description: input.description?.trim() || null, query: input.query.trim(), chart: input.chart, labelColumn: input.label_column ?? null, valueColumn: input.value_column ?? null, visibility: input.visibility, owner: fixtureUser, version: 1, updatedAt: new Date().toISOString(), canEdit: true, ownerPlugin: null};
      reports.push(created);
      return structuredClone(created);
    },
    async updateReport(id, version, changes) {
      const found = reports.find(item => item.id === id);
      if (!found) throw new ObjectsApiError('missing');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      Object.assign(found, {
        ...(changes.name !== undefined ? {name: changes.name.trim()} : {}),
        ...(changes.query !== undefined ? {query: changes.query.trim()} : {}),
        ...(changes.chart !== undefined ? {chart: changes.chart} : {}),
        ...(changes.label_column !== undefined ? {labelColumn: changes.label_column} : {}),
        ...(changes.value_column !== undefined ? {valueColumn: changes.value_column} : {}),
        ...(changes.visibility !== undefined ? {visibility: changes.visibility} : {}),
        version: found.version + 1,
      });
      return structuredClone(found);
    },
    async deleteReport(id) { reports.splice(0, reports.length, ...reports.filter(item => item.id !== id)); },
    async members() { return {members: structuredClone(members), canManage: true}; },
    async roles() { return [{id: 'role-admin', name: 'Administrator'}, {id: 'role-viewer', name: 'Viewer'}]; },
    async setManager(userId, managerId) {
      const member = members.find(item => item.id === userId);
      if (!member) throw new ObjectsApiError('missing');
      member.managerId = managerId;
    },
    async composite(operations) {
      // All or none, as the server runs it: a failure removes what was made and leaves the rest unrun.
      const done = new Map<string, ObjectRecord>();
      const results: CompositeResult[] = [];
      let failed = false;
      for (const operation of operations) {
        if (failed) { results.push({reference: operation.reference, error: new ObjectsApiError('unavailable', 'composite.not_run')}); continue; }
        const values = Object.fromEntries(Object.entries(operation.values).map(([key, value]) => {
          const reference = typeof value === 'string' ? /^@\{([A-Za-z][A-Za-z0-9_]*)\.id\}$/.exec(value)?.[1] : undefined;
          return [key, reference ? done.get(reference)?.id ?? value : value];
        }));
        try {
          const created = await this.createRecord(operation.object, values);
          done.set(operation.reference, created);
          results.push({reference: operation.reference, record: created});
        } catch (reason) {
          failed = true;
          results.push({reference: operation.reference, error: reason instanceof ObjectsApiError ? reason : new ObjectsApiError('unavailable')});
        }
      }
      if (failed) {
        for (const [, record] of done) for (const list of Object.values(records)) {
          const index = list.findIndex(item => item.id === record.id);
          if (index >= 0) list.splice(index, 1);
        }
        return results.map(result => result.record ? {reference: result.reference, error: new ObjectsApiError('conflict', 'composite.rolled_back')} : result);
      }
      return results;
    },
  };
}

export function resolveObjectsClient(workspaceId: string): ObjectsClient {
  return import.meta.env.MODE === 'test' ? createFixtureObjectsClient() : createObjectsApiClient(workspaceId);
}

/** Photos and a signature where only text fits, and what history says of them (ADR 0055 §8): numbers and the signer, never an id. */
function fileValueText(value: unknown): string {
  if (Array.isArray(value)) return value.length > 0 ? activeText('files.value.photos', {count: value.length}) : '';
  if (typeof value !== 'object' || value === null) return '';
  const said = value as Record<string, unknown>;
  if (typeof said.signer === 'string') return said.signer;
  const parts = [['added', 'files.value.added'], ['removed', 'files.value.removed'], ['captions', 'files.value.captions'], ['order', 'files.value.order']] as const;
  return parts.flatMap(([key, message]) => {
    const list = said[key];
    return Array.isArray(list) && list.length > 0 ? [activeText(message, {count: list.length})] : [];
  }).join(', ');
}

/** A field value as display text; lookups show the related record's name when the caller can read it. */
export function formatValue(field: ObjectField, value: unknown, related: Record<string, string> = {}): string {
  if (value === undefined || value === null || value === '') return '';
  if (field.type === 'formula') return formatValue({...field, type: field.formulaType ?? 'text'}, value, related);
  if (field.type === 'rollup') return formatValue({...field, type: field.formulaType ?? 'number'}, value, related);
  if (holdsReference(field.type) && typeof value === 'string') return related[value] ?? value;
  if (field.type === 'boolean') return activeText(value === true ? 'common.yes' : 'common.no');
  if (field.type === 'picklist') return field.options.find(option => option.value === value)?.label ?? String(value);
  if (field.type === 'multi_picklist' && Array.isArray(value)) return value.map(item => field.options.find(option => option.value === item)?.label ?? String(item)).join(', ');
  if (field.type === 'text_list' && Array.isArray(value)) return value.map(String).join(', ');
  if (field.type === 'address') return addressText(value);
  if (field.type === 'photos' || field.type === 'signature') return fileValueText(value);
  if (field.type === 'currency' && typeof value === 'number') return value.toLocaleString(formatLocale(), {minimumFractionDigits: 2, maximumFractionDigits: 2});
  if (field.type === 'percent' && typeof value === 'number') return activeText('common.percent', {value});
  if (field.type === 'date' && typeof value === 'string') {
    const date = new Date(`${value}T00:00:00`);
    return Number.isNaN(date.getTime()) ? value : date.toLocaleDateString(formatLocale(), {day: 'numeric', month: 'short', year: 'numeric'});
  }
  if (field.type === 'date_time' && typeof value === 'string') {
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'});
  }
  return String(value);
}
