// The calendar view's date arithmetic (#357): which days a view shows, the
// record query that fetches only them, and the value a move saves. Days are
// counted in the member's time zone, the browser's, as every date-time the
// web shows is (`formatValue`, `datetime-local` inputs); the API stores UTC.
// Days are built from their year, month and day, never by adding hours, so
// a daylight-saving change never shifts a day.

import {canReadField, type ObjectDescription, type ObjectField} from './api';
import type {Weekday} from './calendarLocale';

/** Month, week and day on wider screens; the agenda on phones. */
export type CalendarView = 'month' | 'week' | 'day' | 'agenda';

/** A day in the member's time zone, as `YYYY-MM-DD`. */
export type DayKey = string;

/** The days a view shows: from `start`, inclusive, to `end`, exclusive, both local midnights. */
export type CalendarRange = {start: Date; end: Date; days: Date[]};

/** Records one page of the query asks for, the most the query language serves. */
export const CALENDAR_PAGE = 200;
/** The most entries one view loads; past it the view says some are not shown. */
export const CALENDAR_MAX_ENTRIES = 600;
/** The most pages one view asks for, whatever the pages hold. */
export const CALENDAR_MAX_PAGES = Math.ceil(CALENDAR_MAX_ENTRIES / CALENDAR_PAGE);

const pad = (value: number, size = 2) => String(value).padStart(size, '0');

// The calendar keeps to the years 1000 to 9999, which every day key, date input and query literal spells with four digits.
const firstTime = new Date(1000, 0, 1).getTime();
const pastLastTime = new Date(10000, 0, 1).getTime();

/** A date within the years 1000 to 9999: one earlier is the first day, one later the last. */
export function clampDate(date: Date): Date {
  const time = date.getTime();
  if (time < firstTime) return new Date(1000, 0, 1);
  if (time >= pastLastTime) return new Date(9999, 11, 31);
  return date;
}

export function dayKey(date: Date): DayKey {
  const day = clampDate(date);
  return `${pad(day.getFullYear(), 4)}-${pad(day.getMonth() + 1)}-${pad(day.getDate())}`;
}

/** A day key as its local midnight; an invalid key is undefined. */
export function parseDayKey(key: string): Date | undefined {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(key);
  if (!match) return undefined;
  const [year, month, day] = [Number(match[1]), Number(match[2]) - 1, Number(match[3])];
  const date = new Date(year, month, day);
  return date.getFullYear() === year && date.getMonth() === month && date.getDate() === day ? date : undefined;
}

export function startOfDay(date: Date): Date {
  const day = clampDate(date);
  return new Date(day.getFullYear(), day.getMonth(), day.getDate());
}

/** `count` calendar days later, at the same local time, whatever daylight saving does in between. */
export function addDays(date: Date, count: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + count, date.getHours(), date.getMinutes(), date.getSeconds(), date.getMilliseconds());
}

/** The first day of the week `date` is in, for a locale whose weeks start on `firstDay` (`firstDayOfWeek`). */
export function startOfWeek(date: Date, firstDay: Weekday): Date {
  const day = startOfDay(date);
  return addDays(day, -((day.getDay() - firstDay + 7) % 7));
}

function daysBetween(start: Date, end: Date): Date[] {
  const days: Date[] = [];
  for (let day = start; day < end; day = addDays(day, 1)) days.push(day);
  return days;
}

/** The days a view shows around `anchor`. A month is whole weeks of the member's locale around its first and last day. */
export function viewRange(view: CalendarView, anchor: Date, firstDay: Weekday): CalendarRange {
  const day = startOfDay(anchor);
  let start: Date;
  let end: Date;
  if (view === 'month') {
    start = startOfWeek(new Date(day.getFullYear(), day.getMonth(), 1), firstDay);
    end = addDays(startOfWeek(new Date(day.getFullYear(), day.getMonth() + 1, 0), firstDay), 7);
  } else if (view === 'day') {
    start = day;
    end = addDays(day, 1);
  } else {
    // A week; the agenda lists a week too, one day strip at a time.
    start = startOfWeek(day, firstDay);
    end = addDays(start, 7);
  }
  return {start, end, days: daysBetween(start, end)};
}

/** The anchor one period earlier or later. A month keeps the day where it can, else the month's last day. */
export function shiftAnchor(view: CalendarView, anchor: Date, step: number): Date {
  const day = startOfDay(anchor);
  if (view === 'month') {
    const last = new Date(day.getFullYear(), day.getMonth() + step + 1, 0).getDate();
    return clampDate(new Date(day.getFullYear(), day.getMonth() + step, Math.min(day.getDate(), last)));
  }
  return clampDate(addDays(day, view === 'day' ? step : step * 7));
}

/** The date and date-time fields a calendar can show: readable, and indexed, since the query filters on them. */
export function calendarFieldsOf(object: ObjectDescription): ObjectField[] {
  return object.fields.filter(field => (field.type === 'date' || field.type === 'date_time') && field.indexed && canReadField(field));
}

// API names are checked before they go into query text, though they come from the server.
const apiNamePattern = /^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)*(:[A-Za-z_][A-Za-z0-9_]*)?$/;

export class CalendarQueryError extends Error {}

/** Text as a query-language string literal for LIKE: quotes, escapes and wildcards escaped, wrapped in `%…%`. */
export function likeContaining(text: string): string {
  const escaped = text.replace(/[\\'%_\n\r\t]/g, character => ({'\\': '\\\\', '\'': '\\\'', '%': '\\%', '_': '\\_', '\n': '\\n', '\r': '\\r', '\t': '\\t'})[character] ?? character);
  return `'%${escaped}%'`;
}

/** The query-language literal for the start of a day: the date itself for a date field, its local midnight in UTC for a date-time. */
function boundary(field: ObjectField, day: Date): string {
  return field.type === 'date' ? dayKey(day) : clampDate(day).toISOString();
}

/** The alias the query gives the calendar's field, so rows read it the same way whatever its API name. */
export const VALUE_KEY = 'calendar_value';
/** The alias the query gives the field where an entry ends, when the object declares one. */
export const END_KEY = 'calendar_end_value';

/**
 * The field where entries end when the calendar shows the field the object
 * is scheduled by (`calendar_start` and `calendar_end`, ADR 0041 §4): of the
 * start's type and readable, else none. An end the member cannot read is
 * not described at all, so the calendar shows starts alone.
 */
export function calendarEndOf(object: ObjectDescription, field: ObjectField): ObjectField | undefined {
  if (!object.calendarStart || object.calendarStart !== field.apiName || !object.calendarEnd) return undefined;
  const end = object.fields.find(item => item.apiName === object.calendarEnd);
  return end && end.type === field.type && canReadField(end) ? end : undefined;
}

export type CalendarStatus = 'active' | 'archived' | 'all';

/**
 * The record query for the records whose field falls in the range, in the
 * order the calendar lists them. With an indexed end (the query filters
 * only on indexed fields), a record that started earlier and is still
 * going when the range starts is in it too: a date ends on its last day, a
 * date-time at its moment. Every name is an API name the server sent
 * and checked here; the only member text, the search, is an escaped literal.
 */
export function rangeQuery(object: ObjectDescription, field: ObjectField, range: Pick<CalendarRange, 'start' | 'end'>, options: {search?: string; status?: CalendarStatus; end?: ObjectField} = {}): string {
  if (!apiNamePattern.test(object.apiName) || !apiNamePattern.test(field.apiName) || (options.end && !apiNamePattern.test(options.end.apiName))) throw new CalendarQueryError('The calendar cannot query this object.');
  const from = `${field.apiName} >= ${boundary(field, range.start)}`;
  const still = options.end?.indexed ? ` OR ${options.end.apiName} ${field.type === 'date' ? '>=' : '>'} ${boundary(field, range.start)}` : '';
  const conditions = [still ? `(${from}${still})` : from, `${field.apiName} < ${boundary(field, range.end)}`];
  const search = options.search?.trim();
  if (search) conditions.push(`name LIKE ${likeContaining(search)}`);
  if (options.status === 'archived') conditions.push('archived_at != null');
  const end = options.end ? `${options.end.apiName} AS ${END_KEY}, ` : '';
  return `SELECT name, version, ${end}${field.apiName} AS ${VALUE_KEY} FROM ${object.apiName} WHERE ${conditions.join(' AND ')} ORDER BY ${field.apiName} ASC`;
}

// An RFC 3339 date-time, as the server sends it: up to nine fractional digits, and `Z` or an offset.
const instantPattern = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?(Z|[+-]\d{2}:\d{2})$/i;

/**
 * A date-time read from its parts, never by the engine's date parser, which
 * some engines refuse for six fractional digits. Undefined when it is not
 * an RFC 3339 date-time or names a day or time that does not exist.
 */
export function parseInstant(value: string): Date | undefined {
  const match = instantPattern.exec(value);
  if (!match) return undefined;
  const [year, month, day, hours, minutes, seconds] = [1, 2, 3, 4, 5, 6].map(index => Number(match[index] ?? 0)) as [number, number, number, number, number, number];
  const milliseconds = Number((match[7] ?? '').padEnd(3, '0').slice(0, 3));
  if (month < 1 || month > 12 || hours > 23 || minutes > 59 || seconds > 59) return undefined;
  const at = new Date(0);
  at.setUTCFullYear(year, month - 1, day);
  at.setUTCHours(hours, minutes, seconds, milliseconds);
  if (at.getUTCFullYear() !== year || at.getUTCMonth() !== month - 1 || at.getUTCDate() !== day) return undefined;
  const zone = (match[8] ?? 'Z').toUpperCase();
  if (zone === 'Z') return at;
  const [offsetHours, offsetMinutes] = [Number(zone.slice(1, 3)), Number(zone.slice(4, 6))];
  if (offsetHours > 23 || offsetMinutes > 59) return undefined;
  const sign = zone.startsWith('-') ? -1 : 1;
  return new Date(at.getTime() - sign * (offsetHours * 60 + offsetMinutes) * 60_000);
}

/** Whether two values of the field name the same day or instant, however each is spelled. */
export function sameValue(field: ObjectField, a: string, b: string): boolean {
  if (field.type === 'date') return a.slice(0, 10) === b.slice(0, 10);
  const [first, second] = [parseInstant(a), parseInstant(b)];
  return first && second ? first.getTime() === second.getTime() : a === b;
}

/**
 * One record on the calendar. `at` is the local moment for a date-time, the
 * local midnight for a date. `end` and `endValue` are where it ends, when
 * the object declares an end and the record has one no earlier than `at`.
 */
export type CalendarEntry = {id: string; name: string; version: number; value: string; day: DayKey; at: Date; allDay: boolean; end?: Date; endValue?: string};

/** A field's value as its moment: the local midnight of a date, the instant of a date-time. */
function momentOf(field: Pick<ObjectField, 'type'>, value: string): Date | undefined {
  return field.type === 'date' ? parseDayKey(value.slice(0, 10)) : parseInstant(value);
}

/** A query row as an entry; a row without an id or a usable value is left out. Names are data, shown as text. */
export function entryFromRow(field: ObjectField, row: Record<string, unknown>): CalendarEntry | undefined {
  const entry = startEntry(field, row);
  const endValue = row[END_KEY];
  if (!entry || typeof endValue !== 'string') return entry;
  const end = momentOf(field, endValue);
  // An end before the start is drawn as the start alone; validation is the server's.
  return end && end.getTime() >= entry.at.getTime() ? {...entry, end, endValue} : entry;
}

function startEntry(field: ObjectField, row: Record<string, unknown>): CalendarEntry | undefined {
  const id = row.id;
  const value = row[VALUE_KEY];
  if (typeof id !== 'string' || !id || typeof value !== 'string') return undefined;
  const name = typeof row.name === 'string' && row.name ? row.name : id;
  const version = typeof row.version === 'number' ? row.version : 0;
  if (field.type === 'date') {
    const at = parseDayKey(value.slice(0, 10));
    return at ? {id, name, version, value, day: dayKey(at), at, allDay: true} : undefined;
  }
  const at = parseInstant(value);
  return !at ? undefined : {id, name, version, value, day: dayKey(at), at, allDay: false};
}

/**
 * The value a move to `day` saves. A date is the day; a date-time keeps its
 * local time of day unless a slot gives an hour, when it keeps its minutes.
 */
export function movedValue(field: ObjectField, entry: Pick<CalendarEntry, 'at'>, day: Date, hour?: number): string {
  if (field.type === 'date') return dayKey(day);
  const moved = new Date(day.getFullYear(), day.getMonth(), day.getDate(), hour ?? entry.at.getHours(), entry.at.getMinutes(), hour === undefined ? entry.at.getSeconds() : 0);
  return moved.toISOString();
}

/**
 * Where a schedule ends once its start moves from `from` to `to`: as far on
 * as the start went, so it keeps its length. A date moves by whole days; a
 * date-time by the exact time between, so an hour's visit stays an hour
 * across a daylight-saving change. List rows' Reschedule and the calendar
 * both use it. Undefined without both old values, or for another type.
 */
export function movedEnd(field: Pick<ObjectField, 'type'>, from: unknown, to: string, end: unknown): string | undefined {
  if ((field.type !== 'date' && field.type !== 'date_time') || typeof from !== 'string' || typeof end !== 'string') return undefined;
  const [before, after, ending] = [momentOf(field, from), momentOf(field, to), momentOf(field, end)];
  if (!before || !after || !ending) return undefined;
  const shift = after.getTime() - before.getTime();
  if (field.type === 'date') return dayKey(addDays(ending, Math.round(shift / 86_400_000)));
  return new Date(ending.getTime() + shift).toISOString();
}

/** A moment as its place on the grid's local clock, in hours from midnight. */
const clockHours = (date: Date) => date.getHours() + date.getMinutes() / 60 + date.getSeconds() / 3600;

/**
 * Where a timed entry runs on one day's grid (its start day unless given),
 * in local-clock hours from midnight: the hour rows are the local clock's,
 * so a clock change never stretches or shrinks an entry. It runs from its
 * start, or from midnight on a later day, to its end, or to midnight when
 * it ends on a later day, and is at least half an hour tall so its label
 * fits; without an end it fills its start hour's row.
 */
function localSpan(entry: Pick<CalendarEntry, 'at' | 'end'>, day: Date = entry.at): {from: number; to: number} {
  if (!entry.end) {
    const hour = entry.at.getHours();
    return {from: hour, to: hour + 1};
  }
  const dayStart = startOfDay(day);
  const from = entry.at.getTime() >= dayStart.getTime() ? clockHours(entry.at) : 0;
  const midnight = addDays(dayStart, 1);
  const to = entry.end.getTime() >= midnight.getTime() ? 24 : clockHours(entry.end);
  return {from, to: Math.min(24, Math.max(to, from + 0.5))};
}

/** Whether an entry began on a day before this one and is drawn here as it carries on. */
export function continues(entry: Pick<CalendarEntry, 'at'>, day: Date): boolean {
  return entry.at.getTime() < startOfDay(day).getTime();
}

/** The hour row a timed entry starts in on this day: its start hour, or midnight's on a day it carries on into. */
export function firstHour(entry: Pick<CalendarEntry, 'at' | 'end'>, day: Date = entry.at): number {
  return Math.floor(localSpan(entry, day).from);
}

/** The hour rows a timed entry covers on a day (its start day unless given): from its first hour's row to its end's (an end on the hour closes the row before), at least one. */
export function hoursCovered(entry: Pick<CalendarEntry, 'at' | 'end'>, day?: Date): number {
  const {from, to} = localSpan(entry, day);
  return Math.max(1, Math.ceil(to) - Math.floor(from));
}

/** Where a timed entry sits in its first hour row on a day and how many rows tall it is there, in local-clock hours. */
export function timedPlace(entry: Pick<CalendarEntry, 'at' | 'end'>, day?: Date): {offset: number; length: number} {
  const {from, to} = localSpan(entry, day);
  return {offset: from - Math.floor(from), length: to - from};
}

/**
 * Lanes for one day's timed entries, so entries that overlap sit side by
 * side: each entry's lane and how many lanes its group of overlapping
 * entries needs. An entry that overlaps nothing has the whole width. The
 * day is the one they are drawn on (each one's start day unless given).
 */
export function timedLanes(entries: readonly CalendarEntry[], day?: Date): Map<string, {lane: number; lanes: number}> {
  const placed = new Map<string, {lane: number; lanes: number}>();
  const sorted = [...entries].sort((a, b) => a.at.getTime() - b.at.getTime() || a.name.localeCompare(b.name));
  let group: {id: string; lane: number}[] = [];
  let laneEnds: number[] = [];
  const close = () => { for (const item of group) placed.set(item.id, {lane: item.lane, lanes: laneEnds.length}); group = []; laneEnds = []; };
  for (const entry of sorted) {
    // To the minute, as they are drawn: one ending as the next starts does not overlap it.
    const {from, to} = localSpan(entry, day);
    // A start after every lane has ended begins a new group.
    if (laneEnds.length && laneEnds.every(end => end <= from)) close();
    let lane = laneEnds.findIndex(end => end <= from);
    if (lane === -1) lane = laneEnds.push(to) - 1;
    else laneEnds[lane] = to;
    group.push({id: entry.id, lane});
  }
  close();
  return placed;
}

const QUARTER_MS = 15 * 60_000;

/**
 * The end a drag of an entry's bottom edge gives it: `hours` on the local
 * clock (the grid's rows) of the day its piece is on (its start day unless
 * given), to the nearest quarter hour, no sooner than a quarter hour after
 * the start or into that day, and no later than that day's midnight.
 */
export function resizedEnd(entry: Pick<CalendarEntry, 'at'>, hours: number, on: Date = entry.at): Date {
  const day = startOfDay(on);
  const end = new Date(day.getFullYear(), day.getMonth(), day.getDate(), 0, Math.round(hours * 4) * 15);
  return new Date(Math.min(addDays(day, 1).getTime(), Math.max(earliestEnd(entry, day), end.getTime())));
}

/**
 * The end moved by whole quarter hours from the keyboard, past midnight
 * too, no sooner than a quarter hour after the start, nor (given the day
 * whose piece holds the handle) before a quarter hour into that day; none
 * without an end.
 */
export function nudgedEnd(entry: Pick<CalendarEntry, 'at' | 'end'>, quarters: number, on: Date = entry.at): Date | undefined {
  if (!entry.end) return undefined;
  return new Date(Math.max(earliestEnd(entry, startOfDay(on)), entry.end.getTime() + quarters * QUARTER_MS));
}

/** The soonest a resized end can be: a quarter hour after the start, or after the day's midnight on a day the entry carries on into. */
function earliestEnd(entry: Pick<CalendarEntry, 'at'>, day: Date): number {
  return Math.max(entry.at.getTime(), day.getTime()) + QUARTER_MS;
}

/** Whether an entry's end falls on this day, so its piece here is the last one and holds the resize handle. */
export function endsOn(entry: Pick<CalendarEntry, 'end'>, day: Date): boolean {
  return entry.end !== undefined && entry.end.getTime() <= addDays(startOfDay(day), 1).getTime();
}

/** The value a new record starts with from a slot: the day, or its local hour (09:00 when the slot has none). */
export function slotValue(field: ObjectField, day: Date, hour?: number): string {
  if (field.type === 'date') return dayKey(day);
  return new Date(day.getFullYear(), day.getMonth(), day.getDate(), hour ?? 9).toISOString();
}

/** What the Move dialog's input holds: `YYYY-MM-DD` or a local `YYYY-MM-DDTHH:mm`. */
export function inputValue(field: ObjectField, entry: Pick<CalendarEntry, 'at'>): string {
  if (field.type === 'date') return dayKey(entry.at);
  return `${dayKey(entry.at)}T${pad(entry.at.getHours())}:${pad(entry.at.getMinutes())}`;
}

/**
 * A Move dialog input as the value to save; undefined when it is empty or
 * not a date. The input shows minutes only, so when its time of day is the
 * entry's, the entry's seconds and fraction are kept.
 */
export function valueFromInput(field: ObjectField, text: string, keep?: Pick<CalendarEntry, 'at'>): string | undefined {
  if (field.type === 'date') return parseDayKey(text) ? text : undefined;
  const match = /^(\d{4}-\d{2}-\d{2})T(\d{2}):(\d{2})$/.exec(text);
  const day = match ? parseDayKey(match[1] ?? '') : undefined;
  if (!match || !day) return undefined;
  const [hours, minutes] = [Number(match[2]), Number(match[3])];
  if (hours > 23 || minutes > 59) return undefined;
  const sameTime = keep !== undefined && keep.at.getHours() === hours && keep.at.getMinutes() === minutes;
  return new Date(day.getFullYear(), day.getMonth(), day.getDate(), hours, minutes, sameTime ? keep.at.getSeconds() : 0, sameTime ? keep.at.getMilliseconds() : 0).toISOString();
}

/**
 * Entries by day, each day in the order the calendar lists them: all-day
 * first, then by time, then by name. An entry with an end is on every day
 * from its start to its end that `days` shows (a date-time ending at
 * midnight is not on the day that midnight starts); without `days`, on its
 * start day alone.
 */
export function entriesByDay(entries: readonly CalendarEntry[], days?: readonly Date[]): Map<DayKey, CalendarEntry[]> {
  const byDay = new Map<DayKey, CalendarEntry[]>();
  const add = (key: DayKey, entry: CalendarEntry) => { const list = byDay.get(key); if (list) list.push(entry); else byDay.set(key, [entry]); };
  for (const entry of entries) {
    if (!days || !entry.end) { add(entry.day, entry); continue; }
    const [start, end] = [entry.at.getTime(), entry.end.getTime()];
    for (const day of days) {
      const dayStart = startOfDay(day).getTime();
      const next = addDays(startOfDay(day), 1).getTime();
      const covers = entry.allDay ? start < next && end >= dayStart : start < next && (end > dayStart || (start >= dayStart && start === end));
      if (covers) add(dayKey(day), entry);
    }
  }
  for (const list of byDay.values()) list.sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.at.getTime() - b.at.getTime() || a.name.localeCompare(b.name));
  return byDay;
}
