// The board view's model (ADR 0037 §3) as pure functions, so it is tested
// without a browser: which picklist groups the board, its columns, where a
// card may move, which moves go through the record form, and how a move
// changes the columns the board holds.

import {canEditField, optionOutcome, readableFields, type ObjectDescription, type ObjectField, type ObjectRecord, type PicklistOption} from './api';

/** Cards a column loads at a time (ADR 0037 §3). */
export const BOARD_PAGE = 25;

/** One column as the board holds it: the cards loaded so far and the cursor to the rest. */
export type BoardColumn = {records: ObjectRecord[]; next: string | null; status: 'loading' | 'ready' | 'failed'; more: boolean};

export type BoardColumns = Record<string, BoardColumn>;

/** The picklist a board groups by: the object's path field, else its first single-value picklist (ADR 0037 §3). */
export function boardFieldOf(object: ObjectDescription): ObjectField | undefined {
  const readable = (field: ObjectField) => field.type === 'picklist' && field.access?.read !== false;
  return object.fields.find(field => field.apiName === object.pathField && readable(field)) ?? object.fields.find(readable);
}

/** The board's columns: active open values in order, then closed ones when asked for. Inactive values are never columns. */
export function boardColumns(field: ObjectField, showClosed: boolean): PicklistOption[] {
  return field.options.filter(option => option.active && (showClosed || optionOutcome(option) === 'open'));
}

/** Whether the member may move cards: edit access to the object and to the grouping field. */
export function canMoveCards(object: ObjectDescription, field: ObjectField): boolean {
  return object.access.edit && canEditField(field);
}

/**
 * Where a card holding `from` may move: every other active value, the open
 * ones first and the closing ones after them, as on the record's path.
 */
export function moveTargets(field: ObjectField, from: string): {open: PicklistOption[]; closing: PicklistOption[]} {
  const others = field.options.filter(option => option.active && option.value !== from);
  return {open: others.filter(option => optionOutcome(option) === 'open'), closing: others.filter(option => optionOutcome(option) !== 'open')};
}

/**
 * Whether a move into `option` opens the record form with the value set
 * rather than saving straight away: a closing value, so rules that need
 * more fields to close (a lost reason) are met in one save (ADR 0037 §2).
 */
export function movesThroughForm(option: PicklistOption | undefined): boolean {
  return option !== undefined && optionOutcome(option) !== 'open';
}

/** The field a column totals: the object's first readable currency field. */
export function totalFieldOf(object: ObjectDescription): ObjectField | undefined {
  return readableFields(object.fields).find(field => field.type === 'currency');
}

/** The sum of `field` over the cards loaded, or null when none holds a number. */
export function columnTotal(records: readonly ObjectRecord[], field: ObjectField | undefined): number | null {
  if (!field) return null;
  let total: number | null = null;
  for (const record of records) {
    const value = record.values[field.apiName];
    if (typeof value === 'number' && Number.isFinite(value)) total = (total ?? 0) + value;
  }
  return total;
}

/** The fields a card shows under its name: up to three readable ones, the total field counted among them. */
export function cardFieldsOf(object: ObjectDescription, field: ObjectField, total: ObjectField | undefined): ObjectField[] {
  return readableFields(object.fields).filter(item => item.apiName !== field.apiName && item.apiName !== total?.apiName).slice(0, total ? 2 : 3);
}

/**
 * The columns after `record` moves from `from` to `to`: it leaves `from`
 * and joins `to` at `index` (the top by default). A column the board does
 * not show (a hidden closed one) is left alone, so the card is simply not
 * shown there. Returns the card's index in `from`, so a refused move can
 * put it back where it was.
 */
export function placeCard(columns: BoardColumns, record: ObjectRecord, from: string, to: string, index = 0): {columns: BoardColumns; fromIndex: number} {
  const next = {...columns};
  const source = next[from];
  const fromIndex = source ? source.records.findIndex(item => item.id === record.id) : -1;
  if (source) next[from] = {...source, records: source.records.filter(item => item.id !== record.id)};
  const target = next[to];
  if (target) {
    const records = target.records.filter(item => item.id !== record.id);
    records.splice(Math.max(0, Math.min(index, records.length)), 0, record);
    next[to] = {...target, records};
  }
  return {columns: next, fromIndex};
}

/**
 * The columns once a save says where `record` is: shown in `value` only,
 * in its place if it is there already and at the top if not. A column's
 * first page can arrive while the save is under way, with the card where
 * it was before the move or without it, so a save never assumes the card
 * it placed is still there.
 */
export function settleCard(columns: BoardColumns, record: ObjectRecord, value: string): BoardColumns {
  const next: BoardColumns = {};
  for (const [key, column] of Object.entries(columns)) {
    if (key !== value) {
      next[key] = column.records.some(item => item.id === record.id) ? {...column, records: column.records.filter(item => item.id !== record.id)} : column;
      continue;
    }
    const shown = column.records.some(item => item.id === record.id);
    next[key] = {...column, records: shown ? column.records.map(item => item.id === record.id ? record : item) : [record, ...column.records]};
  }
  return next;
}

/** The record with its grouping value set, as the board shows it while a move is saving. */
export function withValue(record: ObjectRecord, field: ObjectField, value: string): ObjectRecord {
  return {...record, values: {...record.values, [field.apiName]: value}};
}
