// The actions a record list row offers (swipe and its ••• menu), derived
// from the object's metadata and the member's rights alone, so the list
// stays domain-neutral: no object is named here. Each action is offered
// only when the member could do the same elsewhere: a link only shows what
// the record already holds, and a write is an ordinary record update or
// delete through the objects API, as the member.

import {mapsDirectionsUrl} from './address';
import {pathFieldOf} from './RecordPath';
import {canEditField, canReadField, optionOutcome, type ObjectDescription, type ObjectField, type ObjectRecord, type PicklistOption} from './api';

export type RowActionKind = 'call' | 'navigate' | 'done' | 'reschedule' | 'delete';

/** Leading actions are revealed by a swipe to the right, trailing ones by a swipe to the left. */
export type RowSide = 'leading' | 'trailing';

export type RowAction =
  /** A `tel:` link to the record's first phone number the member can read. */
  | {kind: 'call'; side: 'leading'; href: string; field: ObjectField}
  /** Directions in Maps to the record's first address the member can read; only opening the link sends it. */
  | {kind: 'navigate'; side: 'leading'; href: string; field: ObjectField}
  /** Sets the path field to its one positive closing value (ADR 0037 §2). */
  | {kind: 'done'; side: 'leading'; field: ObjectField; option: PicklistOption}
  /** Changes the object's declared schedule field (`calendar_start`, ADR 0041 §4). */
  | {kind: 'reschedule'; side: 'trailing'; field: ObjectField; end?: ObjectField}
  /** Moves the record to the recycle bin, after the member confirms. */
  | {kind: 'delete'; side: 'trailing'};

/** Whether a full swipe may run the action without a second tap: only links that open something, never a write. */
export function runsOnFullSwipe(action: RowAction): boolean {
  return action.kind === 'call' || action.kind === 'navigate';
}

/** A stored phone number as a `tel:` link, keeping the international `+` and the digits; null when there are none. */
export function telHref(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const digits = value.replace(/[^+\d]/g, '').replace(/(?!^)\+/g, '');
  return /\d/.test(digits) ? `tel:${digits}` : null;
}

/**
 * The one value of the path field that completes a record: its only active
 * positive closing value. None when the field has no such value, or more
 * than one, since a swipe could not tell which.
 */
export function completionOption(field: ObjectField): PicklistOption | undefined {
  const positive = field.options.filter(option => option.active && optionOutcome(option) === 'positive');
  return positive.length === 1 ? positive[0] : undefined;
}

/** The object's declared schedule field, when it is a date or date-time field the member may change. */
export function scheduleFieldOf(object: ObjectDescription): ObjectField | undefined {
  if (!object.calendarStart) return undefined;
  const field = object.fields.find(item => item.apiName === object.calendarStart);
  return field && (field.type === 'date' || field.type === 'date_time') ? field : undefined;
}

/** The object's declared end field, when it is of the start's type: Reschedule moves it with the start (ADR 0041 §4). */
export function scheduleEndOf(object: ObjectDescription): ObjectField | undefined {
  const start = scheduleFieldOf(object);
  if (!start || !object.calendarEnd || object.calendarEnd === start.apiName) return undefined;
  const field = object.fields.find(item => item.apiName === object.calendarEnd);
  return field?.type === start.type ? field : undefined;
}

const dayMs = 24 * 60 * 60 * 1000;
const asTime = (type: 'date' | 'date_time', value: unknown): number | undefined => {
  if (typeof value !== 'string') return undefined;
  const time = type === 'date' ? (/^\d{4}-\d{2}-\d{2}$/.test(value.slice(0, 10)) ? Date.parse(`${value.slice(0, 10)}T00:00:00Z`) : NaN) : Date.parse(value);
  return Number.isNaN(time) ? undefined : time;
};

/**
 * The end that keeps a schedule's length when its start moves from `from`
 * to `to`: the old end moved by as much. None without both old values.
 */
export function movedEnd(type: 'date' | 'date_time', from: unknown, to: string, end: unknown): string | undefined {
  const [before, after, ending] = [asTime(type, from), asTime(type, to), asTime(type, end)];
  if (before === undefined || after === undefined || ending === undefined) return undefined;
  const moved = new Date(ending + (type === 'date' ? Math.round((after - before) / dayMs) * dayMs : after - before)).toISOString();
  return type === 'date' ? moved.slice(0, 10) : moved;
}

/**
 * The actions one row offers, in the order they are shown: leading Call,
 * Navigate and Done, then trailing Reschedule and Delete. Actions the member
 * cannot perform are left out; the server still decides every write.
 */
export function rowActionsFor(object: ObjectDescription, record: ObjectRecord): RowAction[] {
  if (record.isDeleted) return [];
  // List rows do not carry record rights; the object's permissions stand in, and a refusal is shown when sharing says no.
  const canEdit = record.rights ? record.rights.edit : object.access.edit;
  const canDelete = record.rights ? record.rights.delete : object.access.delete;
  const actions: RowAction[] = [];

  for (const field of object.fields) {
    if (field.type !== 'phone' || !canReadField(field)) continue;
    const href = telHref(record.values[field.apiName]);
    if (href) { actions.push({kind: 'call', side: 'leading', href, field}); break; }
  }
  for (const field of object.fields) {
    if (field.type !== 'address' || !canReadField(field)) continue;
    const href = mapsDirectionsUrl(record.values[field.apiName]);
    if (href) { actions.push({kind: 'navigate', side: 'leading', href, field}); break; }
  }

  const path = pathFieldOf(object);
  const done = path && canEdit && canEditField(path) ? completionOption(path) : undefined;
  if (path && done) {
    const current = path.options.find(option => option.value === record.values[path.apiName]);
    // A record already closed, either way, is not completed again from a list.
    if (!current || optionOutcome(current) === 'open') actions.push({kind: 'done', side: 'leading', field: path, option: done});
  }

  const schedule = scheduleFieldOf(object);
  const end = scheduleEndOf(object);
  // Moving the start alone would leave a declared end behind, so the member needs to be able to change both.
  if (schedule && canEdit && canEditField(schedule) && (!end || canEditField(end))) actions.push({kind: 'reschedule', side: 'trailing', field: schedule, ...(end ? {end} : {})});
  if (canDelete) actions.push({kind: 'delete', side: 'trailing'});
  return actions;
}
