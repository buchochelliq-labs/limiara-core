import {afterAll, afterEach, beforeAll, describe, expect, it, vi} from 'vitest';
import type {ObjectDescription, ObjectField} from './api';
import {calendarFixtureObject, DUE_ON, ENDS_AT, STARTS_AT} from './calendarFixture';
import {sourceText} from '../i18n';
import {firstDayOfWeek} from './calendarLocale';
import {addDays, calendarEndOf, calendarFieldsOf, continues, END_KEY, endsOn, firstHour, hoursCovered, movedEnd, nudgedEnd, resizedEnd, timedLanes, timedPlace, parseInstant, sameValue, startOfDay, CalendarQueryError, dayKey, entriesByDay, entryFromRow, inputValue, likeContaining, movedValue, parseDayKey, rangeQuery, shiftAnchor, slotValue, startOfWeek, valueFromInput, VALUE_KEY, viewRange} from './calendarRange';

// Paris changes the clock on 29 March and 25 October 2026.
beforeAll(() => { vi.stubEnv('TZ', 'Europe/Paris'); });
afterAll(() => { vi.unstubAllEnvs(); });
afterEach(() => vi.restoreAllMocks());

const object = calendarFixtureObject();
const startsAt = object.fields.find(item => item.apiName === STARTS_AT) as ObjectField;
const dueOn = object.fields.find(item => item.apiName === DUE_ON) as ObjectField;
const keys = (days: Date[]) => days.map(dayKey);

describe('the first day of the week', () => {
  it('comes from the locale through Intl', () => {
    expect(firstDayOfWeek('en-US')).toBe(0);
    expect(firstDayOfWeek('en-GB')).toBe(1);
    expect(firstDayOfWeek('he-IL')).toBe(0);
    expect(firstDayOfWeek('ar-EG')).toBe(6);
  });

  it('falls back to the region where the engine has no week info', () => {
    const proto = Intl.Locale.prototype as unknown as Record<string, unknown>;
    const original = Object.getOwnPropertyDescriptor(proto, 'weekInfo');
    const getWeekInfo = Object.getOwnPropertyDescriptor(proto, 'getWeekInfo');
    Object.defineProperty(proto, 'weekInfo', {configurable: true, get: () => undefined});
    if (getWeekInfo) Object.defineProperty(proto, 'getWeekInfo', {configurable: true, value: undefined});
    try {
      expect(firstDayOfWeek('en-US')).toBe(0);
      expect(firstDayOfWeek('fr-FR')).toBe(1);
      expect(firstDayOfWeek('fa-IR')).toBe(6);
      expect(firstDayOfWeek('not a locale')).toBe(1);
    } finally {
      if (original) Object.defineProperty(proto, 'weekInfo', original);
      if (getWeekInfo) Object.defineProperty(proto, 'getWeekInfo', getWeekInfo);
    }
  });
});

describe('view ranges', () => {
  it('fills a month with whole weeks of the locale', () => {
    // February 2026 starts on a Sunday and ends on a Saturday.
    const monday = viewRange('month', new Date(2026, 1, 14), 1);
    expect(dayKey(monday.start)).toBe('2026-01-26');
    expect(dayKey(monday.end)).toBe('2026-03-02');
    expect(monday.days).toHaveLength(35);
    const sunday = viewRange('month', new Date(2026, 1, 14), 0);
    expect(dayKey(sunday.start)).toBe('2026-02-01');
    expect(dayKey(sunday.end)).toBe('2026-03-01');
    expect(sunday.days).toHaveLength(28);
    // A Saturday-first week (ar-EG): 31 January is a Saturday.
    expect(dayKey(viewRange('month', new Date(2026, 1, 14), 6).start)).toBe('2026-01-31');
  });

  it('takes six weeks when a month needs them, and crosses the year', () => {
    const range = viewRange('month', new Date(2026, 7, 31), 1);
    expect(dayKey(range.start)).toBe('2026-07-27');
    expect(range.days).toHaveLength(42);
    const december = viewRange('month', new Date(2026, 11, 7), 1);
    expect(dayKey(december.end)).toBe('2027-01-04');
  });

  it('counts whole days across a daylight-saving change', () => {
    const autumn = viewRange('week', new Date(2026, 9, 25), 1);
    expect(keys(autumn.days)).toEqual(['2026-10-19', '2026-10-20', '2026-10-21', '2026-10-22', '2026-10-23', '2026-10-24', '2026-10-25']);
    expect(autumn.days.every(day => day.getHours() === 0)).toBe(true);
    const spring = viewRange('week', new Date(2026, 2, 29), 0);
    expect(keys(spring.days)[0]).toBe('2026-03-29');
    expect(dayKey(spring.end)).toBe('2026-04-05');
    expect(addDays(new Date(2026, 2, 28, 12), 1).getHours()).toBe(12);
    const day = viewRange('day', new Date(2026, 9, 25, 15), 1);
    // That day lasts 25 hours.
    expect((day.end.getTime() - day.start.getTime()) / 3_600_000).toBe(25);
  });

  it('moves by a month, keeping the day where it can', () => {
    expect(dayKey(shiftAnchor('month', new Date(2026, 0, 31), 1))).toBe('2026-02-28');
    expect(dayKey(shiftAnchor('month', new Date(2028, 0, 31), 1))).toBe('2028-02-29');
    expect(dayKey(shiftAnchor('month', new Date(2026, 0, 15), -1))).toBe('2025-12-15');
    expect(dayKey(shiftAnchor('week', new Date(2026, 9, 22), 1))).toBe('2026-10-29');
    expect(dayKey(shiftAnchor('day', new Date(2026, 11, 31), 1))).toBe('2027-01-01');
    expect(dayKey(startOfWeek(new Date(2026, 11, 6), 1))).toBe('2026-11-30');
    expect(dayKey(startOfWeek(new Date(2026, 11, 6), 0))).toBe('2026-12-06');
  });

  it('reads only real day keys', () => {
    expect(parseDayKey('2026-02-29')).toBeUndefined();
    expect(parseDayKey('2028-02-29')?.getDate()).toBe(29);
    expect(parseDayKey('29/02/2028')).toBeUndefined();
  });
});

describe('the range query', () => {
  it('asks a date-time field for the local days as UTC instants', () => {
    const range = viewRange('week', new Date(2026, 9, 22), 1);
    expect(rangeQuery(object, startsAt, range)).toBe(`SELECT name, version, ${STARTS_AT} AS ${VALUE_KEY} FROM custom:visit WHERE ${STARTS_AT} >= 2026-10-18T22:00:00.000Z AND ${STARTS_AT} < 2026-10-25T23:00:00.000Z ORDER BY ${STARTS_AT} ASC`);
  });

  it('asks a date field for dates, and adds the search and status', () => {
    const range = viewRange('month', new Date(2026, 11, 1), 1);
    expect(rangeQuery(object, dueOn, range, {search: " O'Brien 100%_\\ ", status: 'archived'})).toBe(`SELECT name, version, ${DUE_ON} AS ${VALUE_KEY} FROM custom:visit WHERE ${DUE_ON} >= 2026-11-30 AND ${DUE_ON} < 2027-01-04 AND name LIKE '%O\\'Brien 100\\%\\_\\\\%' AND archived_at != null ORDER BY ${DUE_ON} ASC`);
    expect(likeContaining('a\nb')).toBe("'%a\\nb%'");
  });

  it('refuses names that are not API names', () => {
    const range = viewRange('day', new Date(2026, 11, 1), 1);
    expect(() => rangeQuery({...object, apiName: 'custom:visit WHERE 1'}, dueOn, range)).toThrow(CalendarQueryError);
    expect(() => rangeQuery(object, {...dueOn, apiName: "x' OR"}, range)).toThrow(CalendarQueryError);
    expect(() => rangeQuery({...object, apiName: 'platform.activities:event'}, {...startsAt, apiName: 'platform.activities:starts_at'}, range)).not.toThrow();
  });

  it('offers readable, indexed date and date-time fields only', () => {
    const fields = [...object.fields, {...dueOn, apiName: 'custom:hidden', access: {read: false, edit: false}}, {...dueOn, apiName: 'custom:loose', indexed: false}, {...dueOn, apiName: 'custom:formula', type: 'formula' as const, formulaType: 'date' as const}];
    expect(calendarFieldsOf({...object, fields} as ObjectDescription).map(item => item.apiName)).toEqual([STARTS_AT, DUE_ON]);
  });
});

describe('entries and moves', () => {
  it('reads rows as entries on local days', () => {
    // 23:30 UTC on 24 October is 01:30 on the 25th in Paris.
    const late = entryFromRow(startsAt, {id: 'v1', name: 'Late', version: 3, [VALUE_KEY]: '2026-10-24T23:30:00.000000Z'});
    expect(late).toMatchObject({day: '2026-10-25', allDay: false, version: 3});
    expect(entryFromRow(dueOn, {id: 'v2', name: '', version: 1, [VALUE_KEY]: '2026-10-24'})).toMatchObject({day: '2026-10-24', allDay: true, name: 'v2'});
    expect(entryFromRow(dueOn, {id: 'v3', name: 'x', [VALUE_KEY]: 'soon'})).toBeUndefined();
    expect(entryFromRow(startsAt, {name: 'no id', [VALUE_KEY]: '2026-10-24T10:00:00Z'})).toBeUndefined();
  });

  it('keeps the local time of day when a date-time moves across daylight saving', () => {
    const entry = entryFromRow(startsAt, {id: 'v1', name: 'Visit', version: 1, [VALUE_KEY]: '2026-10-23T07:30:00Z'});
    if (!entry) throw new Error('entry');
    expect(entry.at.getHours()).toBe(9);
    expect(movedValue(startsAt, entry, new Date(2026, 9, 26))).toBe('2026-10-26T08:30:00.000Z');
    expect(movedValue(startsAt, entry, new Date(2026, 9, 26), 14)).toBe('2026-10-26T13:30:00.000Z');
    expect(movedValue(dueOn, entry, new Date(2026, 9, 26))).toBe('2026-10-26');
    expect(slotValue(startsAt, new Date(2026, 9, 26))).toBe('2026-10-26T08:00:00.000Z');
    expect(slotValue(dueOn, new Date(2026, 9, 26))).toBe('2026-10-26');
  });

  it('round-trips the Move dialog input in the local zone', () => {
    const entry = entryFromRow(startsAt, {id: 'v1', name: 'Visit', version: 1, [VALUE_KEY]: '2026-03-29T07:05:00Z'});
    if (!entry) throw new Error('entry');
    expect(inputValue(startsAt, entry)).toBe('2026-03-29T09:05');
    expect(valueFromInput(startsAt, '2026-03-30T09:05')).toBe('2026-03-30T07:05:00.000Z');
    expect(valueFromInput(startsAt, '2026-03-30T25:05')).toBeUndefined();
    expect(valueFromInput(dueOn, '2026-02-30')).toBeUndefined();
    expect(valueFromInput(dueOn, '2026-02-28')).toBe('2026-02-28');
  });

  it('lists a day all-day first, then by time', () => {
    const rows = [
      {id: 'b', name: 'B', version: 1, [VALUE_KEY]: '2026-10-24T12:00:00Z'},
      {id: 'a', name: 'A', version: 1, [VALUE_KEY]: '2026-10-24T08:00:00Z'},
    ];
    const entries = rows.map(row => entryFromRow(startsAt, row)).filter(item => item !== undefined);
    const all = entryFromRow(dueOn, {id: 'c', name: 'C', version: 1, [VALUE_KEY]: '2026-10-24'});
    expect(entriesByDay([...entries, ...(all ? [all] : [])]).get('2026-10-24')?.map(item => item.id)).toEqual(['c', 'a', 'b']);
  });
});

describe('messages', () => {
  it('fills whole sentences and chooses plural forms by count', () => {
    const plain = (text: string) => text.replace(/[\u2068\u2069]/g, '');
    expect(plain(sourceText('objects.calendar.day_entries', {day: 'Monday', count: 1}))).toBe('Monday, 1 entry');
    expect(plain(sourceText('objects.calendar.day_entries', {day: 'Monday', count: 1200}))).toBe('Monday, 1,200 entries');
    expect(plain(sourceText('objects.calendar.moved', {name: 'Visit', when: 'Monday'}))).toBe('Visit moved to Monday.');
  });
});
