// How a card's field values are written (ADR 0041 §5): as the record pages
// write them. A field of the record's object is formatted from the object's
// describe (picklist labels, dates and times in the member's locale); the
// standard user fields show the member's name from the users directory.
// When either cannot be read, the value is still written readably, from its
// shape. Every result is plain text.

import {formatValue, type FieldType, type ObjectDescription, type ObjectField} from '../objects/api';
import {addressText, isMaskedValue} from '../objects/address';
import type {MessageId} from '../i18n';
import {routeObject} from '../shell/apps';
import type {CardAction, CardBody, CardChecklist, CardCompare, CardJourney, CardMap, CardRecord} from './api';

/** Standard fields that hold a member's user id. */
const USER_FIELDS = new Set(['owner', 'created_by', 'updated_by']);
/** Standard fields that hold a timestamp. */
const TIME_FIELDS = new Set(['created_at', 'updated_at', 'touched_at']);

/** The names of the fields every record has: the engine gives them in English. No other field's key is without its owner's prefix. */
const standardNames: Readonly<Record<string, MessageId>> = {
  owner: 'today.widget.field.owner', created_by: 'today.widget.field.created_by', updated_by: 'today.widget.field.updated_by',
  created_at: 'today.widget.field.created_at', updated_at: 'today.widget.field.updated_at', touched_at: 'today.widget.field.touched_at',
};

/** The message naming a field every record has, or nothing for one an object declares. */
export function standardFieldName(key: string): MessageId | undefined {
  return Object.hasOwn(standardNames, key) ? standardNames[key] : undefined;
}

const ISO_DATE = /^\d{4}-\d{2}-\d{2}$/;
const ISO_DATE_TIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})$/;

/** One field as a card shows it. */
export type ShownField = {key: string; label: string; text: string};
/**
 * A record as a card shows it: its fields written out, empty ones left out.
 * A `next` card whose first two fields are a start and an end shows them as
 * one period (ADR 0041 §8), kept as the engine answered them for the
 * component to write in the member's locale.
 */
export type ShownRecord = Omit<CardRecord, 'fields' | 'through'> & {fields: ShownField[]; period?: {start: string; end: string}; through?: ShownThrough[]};
/** The most characters of a value a `next` card shows through its lookup, as the engine cuts it. */
export const THROUGH_TEXT_MAX = 280;

/** A value cut to {@link THROUGH_TEXT_MAX} characters with an ellipsis, as the engine cuts it, should an answer hold a longer one. */
export function clipThrough(text: string): string {
  const characters = [...text];
  return characters.length > THROUGH_TEXT_MAX ? `${characters.slice(0, THROUGH_TEXT_MAX).join('')}\u2026` : text;
}

/** A field shown through the record's lookup, written out; `long` for long text, shown as a note. */
export type ShownThrough = {key: string; label: string; text: string; long: boolean};

/** A card ready to draw. */
export type ShownCard =
  | {presentation: 'list'; records: ShownRecord[]; map?: CardMap}
  | {presentation: 'count'; count: number; compare?: CardCompare}
  | {presentation: 'next'; record: ShownRecord | null; actions: CardAction[]; checklist?: CardChecklist; journey?: CardJourney}
  | Extract<CardBody, {presentation: 'report'}>;

/** Where formatting reads object describes and member names; both may fail, and the value is then written from its shape. */
export type CardLookups = {
  describe(apiName: string): Promise<ObjectDescription | null>;
  userName(id: string): Promise<string | undefined>;
};

function syntheticField(apiName: string, type: FieldType): ObjectField {
  return {apiName, label: apiName, description: null, type, origin: 'system', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 0};
}

/** The type a value seems to have when its field's describe is not at hand. */
function shapeType(value: unknown): FieldType | undefined {
  if (typeof value === 'string' && ISO_DATE_TIME.test(value)) return 'date_time';
  if (typeof value === 'string' && ISO_DATE.test(value)) return 'date';
  if (typeof value === 'boolean') return 'boolean';
  if (typeof value === 'object' && value !== null && !Array.isArray(value)) return 'address';
  return undefined;
}

/**
 * One value as text. `field` is the field's describe when known;
 * `userName` the member's name for a user field. Masked values show their
 * mask; nothing is ever interpreted as markup.
 */
export function formatCardValue(key: string, value: unknown, field?: ObjectField, userName?: string): string {
  if (value === undefined || value === null || value === '') return '';
  if (isMaskedValue(value)) return value.masked;
  if (USER_FIELDS.has(key)) {
    if (userName) return userName;
    if (typeof value === 'object' && !Array.isArray(value)) {
      const name = (value as {name?: unknown}).name;
      if (typeof name === 'string' && name) return name;
      const id = (value as {id?: unknown}).id;
      return typeof id === 'string' ? id : '';
    }
    return String(value);
  }
  if (TIME_FIELDS.has(key)) return formatValue(syntheticField(key, 'date_time'), value);
  if (field) return formatValue(field, value);
  if (Array.isArray(value)) return value.map(item => formatCardValue(key, item)).filter(Boolean).join(', ');
  const type = shapeType(value);
  if (type === 'address') return addressText(value);
  if (type) return formatValue(syntheticField(key, type), value);
  return typeof value === 'object' ? '' : String(value);
}

/** The user id a user field holds, if any. */
function userId(key: string, value: unknown): string | undefined {
  if (!USER_FIELDS.has(key)) return undefined;
  if (typeof value === 'string' && value) return value;
  if (typeof value === 'object' && value !== null && typeof (value as {id?: unknown}).id === 'string') return (value as {id: string}).id;
  return undefined;
}

/**
 * Writes out a card's records with the describes and member names they
 * need. A lookup that fails never fails the card: the value is written
 * from its shape instead.
 */
export async function prepareCard(body: CardBody, lookups: CardLookups): Promise<ShownCard> {
  if (body.presentation === 'count' || body.presentation === 'report') return body;
  const records = body.presentation === 'list' ? body.records : body.record ? [body.record] : [];
  const objects = [...new Set(records.flatMap(record => {
    const object = record.route ? routeObject(record.route) : undefined;
    return object && record.fields.some(field => !USER_FIELDS.has(field.key) && !TIME_FIELDS.has(field.key)) ? [object] : [];
  }))];
  const users = [...new Set(records.flatMap(record => record.fields.map(field => userId(field.key, field.value)).filter((id): id is string => id !== undefined)))];
  const [describes, names] = await Promise.all([
    Promise.all(objects.map(async object => [object, await lookups.describe(object).catch(() => null)] as const)),
    Promise.all(users.map(async id => [id, await lookups.userName(id).catch(() => undefined)] as const)),
  ]);
  const describeOf = new Map(describes);
  const nameOf = new Map(names);
  const show = (record: CardRecord): ShownRecord => {
    const object = record.route ? routeObject(record.route) : undefined;
    const description = object ? describeOf.get(object) : undefined;
    const fields = record.fields.map(field => {
      const described = description?.fields.find(candidate => candidate.apiName === field.key);
      const id = userId(field.key, field.value);
      return {key: field.key, label: field.label, text: formatCardValue(field.key, field.value, described, id ? nameOf.get(id) : undefined)};
    }).filter(field => field.text !== '');
    const {through: given, ...rest} = record;
    const through = (given ?? []).map(field => ({key: field.key, label: field.label, text: clipThrough(formatCardValue(field.key, field.value, undefined, undefined)), long: field.type === 'long_text'})).filter(field => field.text.trim() !== '');
    return {...rest, fields, ...(through.length ? {through} : {})};
  };
  if (body.presentation === 'list') return {presentation: 'list', records: body.records.map(show), ...(body.map ? {map: body.map} : {})};
  const next = body.record ? withPeriod(body.record, show) : null;
  return {presentation: 'next', record: next, actions: next ? body.actions ?? [] : [], ...(next && body.checklist ? {checklist: body.checklist} : {}), ...(next && body.journey ? {journey: body.journey} : {})};
}

/** A `next` record whose first two fields hold date-times, the second not before the first: they are its period. */
function withPeriod(record: CardRecord, show: (record: CardRecord) => ShownRecord): ShownRecord {
  const [start, end] = record.fields;
  const time = (value: unknown): value is string => typeof value === 'string' && ISO_DATE_TIME.test(value) && !Number.isNaN(Date.parse(value));
  if (!start || !end || !time(start.value) || !time(end.value) || Date.parse(end.value) < Date.parse(start.value)) return show(record);
  const shown = show({...record, fields: record.fields.slice(2)});
  return {...shown, period: {start: start.value, end: end.value}};
}

/** Cards in the order Today shows them (ADR 0041 §5): `next` cards first, then the rest as the app lists them. */
export function orderCards<Card extends {presentation: string}>(cards: readonly Card[]): Card[] {
  return [...cards.filter(card => card.presentation === 'next'), ...cards.filter(card => card.presentation !== 'next')];
}

/** How a count compares with its comparison period: the direction and the size of the change. */
export function countTrend(count: number, compare: CardCompare): {direction: 'up' | 'down' | 'same'; difference: number} {
  const difference = count - compare.count;
  return {direction: difference > 0 ? 'up' : difference < 0 ? 'down' : 'same', difference: Math.abs(difference)};
}
