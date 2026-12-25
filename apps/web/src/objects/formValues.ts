import {addressApiValue, addressDraft, withoutCarried} from './address';
import {canReadField, type ObjectDescription, type ObjectField, type ValidationIssue} from './api';

/** The most values a text list holds, and the longest value (ADR 0035 G7; the engine's limits). */
export const TEXT_LIST_MAX_VALUES = 50;
export const TEXT_LIST_MAX_CHARS = 80;

/** What a form input holds for one field: text, a checkbox, or the chosen values of a multi-select. */
export type DraftValue = string | boolean | string[];

/**
 * What a form never shows: computed fields, and those that hold files, whose
 * references only the engine writes. So no form sends one, and no draft of
 * a form keeps one (ADR 0055 §4, ADR 0036 §7).
 */
const notInForms = new Set<string>(['formula', 'rollup', 'photos', 'signature']);

/**
 * Fields a form shows: stored fields the member may read, since formula
 * fields are computed (ADR 0021). Those the member may not change are shown
 * read-only and never sent (G5).
 */
export function editableFields(object: ObjectDescription) {
  return object.fields.filter(field => !notInForms.has(field.type) && canReadField(field));
}

/**
 * `draft` after a refused save, without the address parts this version
 * carried and the engine does not know (`records.address_part_unknown`): an
 * engine older than the server that stored them, as on a device. The form
 * shows no input for them, so they are left out for the next save to go
 * through. The same draft when no address field was refused for that.
 */
export function withoutUnkeptAddressParts<T extends Record<string, DraftValue>>(fields: readonly ObjectField[], draft: T, issues: readonly ValidationIssue[]): T {
  const refused = fields.filter(field => field.type === 'address' && Object.hasOwn(draft, field.apiName)
    && issues.some(issue => issue.field === field.apiName && issue.code === 'records.address_part_unknown'));
  if (refused.length === 0) return draft;
  const next: Record<string, DraftValue> = {...draft};
  for (const field of refused) next[field.apiName] = withoutCarried(draft[field.apiName]);
  return next as T;
}

/** An API value as what a form input holds; the reverse of `toApiValue`. */
export function toDraftValue(field: ObjectField, value: unknown): DraftValue {
  if (field.type === 'boolean') return value === true;
  if (field.type === 'multi_picklist') return Array.isArray(value) ? value.map(String) : [];
  // A text list is edited as chips, one per value (ADR 0035 G7).
  if (field.type === 'text_list') return textListDraft(Array.isArray(value) ? value.map(String) : [], '');
  // An address is edited part by part, kept as a list in a fixed order (ADR 0041).
  if (field.type === 'address') return addressDraft(value);
  if (field.type === 'date_time' && typeof value === 'string') return toLocalInput(value);
  return value === undefined || value === null ? '' : String(value);
}

/** `datetime-local` works in the member's time zone; the API stores UTC. */
function toLocalInput(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const offset = date.getTimezoneOffset() * 60_000;
  return new Date(date.getTime() - offset).toISOString().slice(0, 16);
}

/** What a form input holds as the value the record API takes for its field. */
export function toApiValue(field: ObjectField, value: DraftValue): unknown {
  if (field.type === 'boolean') return value === true;
  if (field.type === 'multi_picklist') return Array.isArray(value) && value.length ? value : null;
  if (field.type === 'text_list') {
    const values = textListValues(value);
    return values.length ? values : null;
  }
  if (field.type === 'address') return addressApiValue(value);
  if (typeof value !== 'string' || value.trim() === '') return null;
  if (field.type === 'number' || field.type === 'currency' || field.type === 'percent') {
    const number = Number(value);
    return Number.isFinite(number) ? number : value;
  }
  if (field.type === 'date_time') {
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? value : date.toISOString();
  }
  return value.trim();
}


/**
 * What a form holds for a text list: its chips, then the text typed but
 * not yet added, so autosaved drafts keep that text too and a save sends
 * it as a value.
 */
export function textListDraft(values: readonly string[], text: string): string[] {
  return [...values, text];
}

/** A text list draft's chips and typed text; the reverse of `textListDraft`. */
export function splitTextListDraft(value: DraftValue): {values: string[]; text: string} {
  // A draft saved before the chip input held one comma-separated line.
  if (typeof value === 'string') return {values: textListValues(value), text: ''};
  if (!Array.isArray(value) || value.length === 0) return {values: [], text: ''};
  return {values: value.slice(0, -1), text: value[value.length - 1] ?? ''};
}

/** The values a text list draft saves: its chips and any typed text, trimmed, blanks left out. */
export function textListValues(value: DraftValue): string[] {
  const items = Array.isArray(value) ? value : typeof value === 'string' ? value.split(',') : [];
  return items.map(item => item.trim()).filter(item => item !== '');
}
