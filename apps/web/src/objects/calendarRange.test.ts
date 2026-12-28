import {createRequire} from 'node:module';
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

  it('is Monday in Portuguese, as the catalogues say, whatever the region; other languages keep their locale\'s', () => {
    for (const locale of ['pt-PT', 'pt', 'pt-US', 'pt-BR']) for (const language of ['pt', 'pt-PT']) expect(firstDayOfWeek(locale, language)).toBe(1);
    expect(firstDayOfWeek('en-US', 'en')).toBe(0);
    expect(firstDayOfWeek('en-GB', 'en')).toBe(1);
    // A language with no catalogue, Brazilian Portuguese for now, takes nothing from Portuguese.
    expect(firstDayOfWeek('pt-BR', 'pt-BR')).toBe(0);
    expect(firstDayOfWeek('ar-EG', 'constructor')).toBe(6);
  });

  it('is Monday in Portugal in every language, unlike CLDR, and the region\'s own elsewhere', () => {
    for (const locale of ['en-PT', 'pt-PT', 'fr-PT', 'en-Latn-PT']) expect(firstDayOfWeek(locale, 'en')).toBe(1);
    expect(firstDayOfWeek('en', 'en')).toBe(0);
    expect(firstDayOfWeek('en-EG', 'en')).toBe(6);
    expect(firstDayOfWeek('en-BR', 'en')).toBe(0);
  });

  it('agrees with the pinned CLDR week data in every region but Portugal where the engine has no week info', () => {
    const days = createRequire(import.meta.url)('cldr-core/supplemental/weekData.json') as {supplemental: {weekData: {firstDay: Record<string, string>}}};
    const proto = Intl.Locale.prototype as unknown as Record<string, unknown>;
    const kept = ['weekInfo', 'getWeekInfo'].map(name => [name, Object.getOwnPropertyDescriptor(proto, name)] as const);
    for (const [name] of kept) Object.defineProperty(proto, name, {configurable: true, value: undefined});
    try {
      const regions = Object.entries(days.supplemental.weekData.firstDay).filter(([region]) => /^[A-Z]{2}$/.test(region));
      expect(regions.length).toBeGreaterThan(100);
      const differ = regions.filter(([region, day]) => firstDayOfWeek(`en-${region}`) !== ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'].indexOf(day)).map(([region]) => region);
      expect(differ).toEqual(['PT']);
    } finally {
      for (const [name, descriptor] of kept) if (descriptor) Object.defineProperty(proto, name, descriptor); else Reflect.deleteProperty(proto, name);
    }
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

describe('values from the server (#357 review)', () => {
  it('reads date-times with six fractional digits, or an offset, by their parts', () => {
    expect(parseInstant('2026-12-09T08:30:00.000000Z')?.toISOString()).toBe('2026-12-09T08:30:00.000Z');
    expect(parseInstant('2026-12-09T08:30:00.123456Z')?.toISOString()).toBe('2026-12-09T08:30:00.123Z');
    expect(parseInstant('2026-12-09T08:30:00+01:00')?.toISOString()).toBe('2026-12-09T07:30:00.000Z');
    expect(parseInstant('2026-12-09T08:30:00.5-02:30')?.toISOString()).toBe('2026-12-09T11:00:00.500Z');
    expect(parseInstant('2026-02-30T08:30:00Z')).toBeUndefined();
    expect(parseInstant('2026-12-09T24:30:00Z')).toBeUndefined();
    expect(parseInstant('9 December 2026')).toBeUndefined();
    expect(entryFromRow(startsAt, {id: 'v1', name: 'Visit', version: 1, [VALUE_KEY]: '2026-12-09T08:30:00.000000Z'})).toMatchObject({day: '2026-12-09', allDay: false});
  });

  it('compares instants, not how they are spelled', () => {
    expect(sameValue(startsAt, '2026-12-09T08:30:00.000000Z', '2026-12-09T08:30:00.000Z')).toBe(true);
    expect(sameValue(startsAt, '2026-12-09T08:30:00.000000Z', '2026-12-09T08:31:00.000Z')).toBe(false);
    expect(sameValue(dueOn, '2026-12-09', '2026-12-09')).toBe(true);
    expect(sameValue(dueOn, '2026-12-09', '2026-12-10')).toBe(false);
  });

  it('keeps the calendar within the years 1000 to 9999', () => {
    expect(dayKey(startOfDay(new Date(12000, 0, 5)))).toBe('9999-12-31');
    expect(dayKey(startOfDay(new Date(-40, 0, 5)))).toBe('1000-01-01');
    expect(dayKey(new Date(12000, 0, 5))).toBe('9999-12-31');
    expect(dayKey(shiftAnchor('month', new Date(9999, 11, 15), 1))).toBe('9999-12-31');
    const end = viewRange('month', new Date(9999, 11, 15), 1);
    expect(rangeQuery(object, dueOn, end)).not.toContain('10000');
    expect(rangeQuery(object, startsAt, end)).not.toMatch(/[+-]\d{6}-/);
    expect(rangeQuery(object, startsAt, viewRange('month', new Date(1000, 0, 15), 1))).not.toMatch(/[+-]\d{6}-/);
  });
});

describe('the Move dialog keeps what the member did not change (#369)', () => {
  it('keeps seconds and fractions unless the time of day changes', () => {
    const entry = entryFromRow(startsAt, {id: 'v1', name: 'Visit', version: 1, [VALUE_KEY]: '2026-12-09T08:30:45.123456Z'});
    if (!entry) throw new Error('entry');
    const unchanged = valueFromInput(startsAt, inputValue(startsAt, entry), entry);
    expect(unchanged && sameValue(startsAt, unchanged, entry.value)).toBe(true);
    expect(valueFromInput(startsAt, '2026-12-10T09:30', entry)).toBe('2026-12-10T08:30:45.123Z');
    expect(valueFromInput(startsAt, '2026-12-10T10:00', entry)).toBe('2026-12-10T09:00:00.000Z');
  });
});

describe('entries that end (ADR 0041 §4)', () => {
  const ending = calendarFixtureObject(false, true);
  const start = ending.fields.find(item => item.apiName === STARTS_AT) as ObjectField;
  const end = ending.fields.find(item => item.apiName === ENDS_AT) as ObjectField;
  // Made once the zone above is set: a date made while the tests are collected is midnight in the machine's own zone.
  let range: {start: Date; end: Date};
  beforeAll(() => { range = {start: new Date(2026, 11, 7), end: new Date(2026, 11, 14)}; });
  const entry = (from: Date, to?: Date, id = 'vis1') => entryFromRow(start, {id, name: id, version: 1, [VALUE_KEY]: from.toISOString(), ...(to ? {[END_KEY]: to.toISOString()} : {})}) as NonNullable<ReturnType<typeof entryFromRow>>;

  it('pair the scheduled start with its end, and nothing else', () => {
    expect(calendarEndOf(ending, start)).toBe(end);
    expect(calendarEndOf(ending, ending.fields.find(item => item.apiName === DUE_ON) as ObjectField)).toBeUndefined();
    expect(calendarEndOf(object, startsAt)).toBeUndefined();
    // An end the member cannot read is not described, so starts show alone.
    expect(calendarEndOf(calendarFixtureObject(false, 'hidden'), start)).toBeUndefined();
    // An end of another type is not one.
    expect(calendarEndOf({...ending, fields: ending.fields.map(item => item === end ? {...item, type: 'date' as const} : item)}, start)).toBeUndefined();
  });

  it('are asked for in the range query, before the start, with those still going when the range starts', () => {
    expect(rangeQuery(ending, start, range, {end})).toBe(`SELECT name, version, ${ENDS_AT} AS ${END_KEY}, ${STARTS_AT} AS ${VALUE_KEY} FROM custom:visit WHERE (${STARTS_AT} >= ${range.start.toISOString()} OR ${ENDS_AT} > ${range.start.toISOString()}) AND ${STARTS_AT} < ${range.end.toISOString()} ORDER BY ${STARTS_AT} ASC`);
    // A date ends on its last day, so one ending on the range's first day is still going.
    const dueEnd = {...end, type: 'date' as const};
    expect(rangeQuery(ending, dueOn, range, {end: dueEnd})).toContain(`(${DUE_ON} >= 2026-12-07 OR ${ENDS_AT} >= 2026-12-07) AND ${DUE_ON} < 2026-12-14`);
    // The query filters only on indexed fields, so an end without an index asks for starts in the range alone.
    expect(rangeQuery(ending, start, range, {end: {...end, indexed: false}})).toContain(`WHERE ${STARTS_AT} >= ${range.start.toISOString()} AND`);
    expect(() => rangeQuery(ending, start, range, {end: {...end, apiName: 'ends; DROP'}})).toThrow(CalendarQueryError);
  });

  it('read the end from the row, and leave out an end before the start', () => {
    const nine = new Date(2026, 11, 9, 9);
    expect(entry(nine, new Date(2026, 11, 9, 10, 30)).end).toEqual(new Date(2026, 11, 9, 10, 30));
    expect(entry(nine, new Date(2026, 11, 9, 8)).end).toBeUndefined();
    expect(entry(nine).end).toBeUndefined();
  });

  it('keep their length when they move, by whole days for a date and exact time for a date-time', () => {
    const visit = entry(new Date(2026, 11, 9, 14), new Date(2026, 11, 9, 16, 30));
    expect(movedEnd(start, visit.value, new Date(2026, 11, 15, 9).toISOString(), visit.endValue)).toBe(new Date(2026, 11, 15, 11, 30).toISOString());
    // Across the October clock change an hour's visit stays an hour long.
    const hour = entry(new Date(2026, 9, 24, 9), new Date(2026, 9, 24, 10));
    expect(Date.parse(movedEnd(start, hour.value, new Date(2026, 9, 26, 9).toISOString(), hour.endValue) ?? '') - new Date(2026, 9, 26, 9).getTime()).toBe(3_600_000);
    const due = entryFromRow(dueOn, {id: 'vis1', name: 'x', version: 1, [VALUE_KEY]: '2026-12-09', [END_KEY]: '2026-12-11'});
    expect(due?.end).toEqual(new Date(2026, 11, 11));
    expect(movedEnd(dueOn, due?.value, '2026-12-14', due?.endValue)).toBe('2026-12-16');
    expect(movedEnd(start, entry(new Date(2026, 11, 9, 9)).value, new Date(2026, 11, 10, 9).toISOString(), undefined)).toBeUndefined();
  });

  it('take a new end from the hour rows, to the quarter hour, after the start and by midnight', () => {
    const visit = entry(new Date(2026, 11, 9, 14), new Date(2026, 11, 9, 16, 30));
    expect(resizedEnd(visit, 17.1)).toEqual(new Date(2026, 11, 9, 17));
    expect(resizedEnd(visit, 17.4)).toEqual(new Date(2026, 11, 9, 17, 30));
    expect(resizedEnd(visit, 13)).toEqual(new Date(2026, 11, 9, 14, 15));
    expect(resizedEnd(visit, 26)).toEqual(new Date(2026, 11, 10));
    // On the local clock: 03:30 on the day Paris skips 02:00 to 03:00 is 03:30.
    expect(resizedEnd(entry(new Date(2026, 2, 29, 1), new Date(2026, 2, 29, 1, 30)), 3.5)).toEqual(new Date(2026, 2, 29, 3, 30));
    // The keyboard moves it a quarter hour at a time, past midnight too.
    expect(nudgedEnd(visit, 2)).toEqual(new Date(2026, 11, 9, 17));
    expect(nudgedEnd(visit, -20)).toEqual(new Date(2026, 11, 9, 14, 15));
    expect(nudgedEnd(entry(new Date(2026, 11, 9, 23), new Date(2026, 11, 9, 23, 45)), 1)).toEqual(new Date(2026, 11, 10));
    expect(nudgedEnd(entry(new Date(2026, 11, 9, 9)), 1)).toBeUndefined();
    // On the last day of an entry over several days, measured from that day and kept on it.
    const overnight = entry(new Date(2026, 11, 9, 18), new Date(2026, 11, 10, 1));
    const lastDay = new Date(2026, 11, 10);
    expect(resizedEnd(overnight, 3.25, lastDay)).toEqual(new Date(2026, 11, 10, 3, 15));
    expect(resizedEnd(overnight, -2, lastDay)).toEqual(new Date(2026, 11, 10, 0, 15));
    expect(resizedEnd(overnight, 30, lastDay)).toEqual(new Date(2026, 11, 11));
    expect(nudgedEnd(overnight, -8, lastDay)).toEqual(new Date(2026, 11, 10, 0, 15));
    expect(nudgedEnd(overnight, 4, lastDay)).toEqual(new Date(2026, 11, 10, 2));
    expect(endsOn(overnight, new Date(2026, 11, 9))).toBe(false);
    expect(endsOn(overnight, lastDay)).toBe(true);
    expect(endsOn(entry(new Date(2026, 11, 9, 22), new Date(2026, 11, 10)), new Date(2026, 11, 9))).toBe(true);
  });

  it('are on every shown day they cover, and only those', () => {
    const days = Array.from({length: 7}, (_, index) => new Date(2026, 11, 7 + index));
    const overnight = entry(new Date(2026, 11, 9, 18), new Date(2026, 11, 10, 1), 'overnight');
    const toMidnight = entry(new Date(2026, 11, 9, 22), new Date(2026, 11, 10), 'toMidnight');
    const earlier = entry(new Date(2026, 11, 1, 9), new Date(2026, 11, 8, 12), 'earlier');
    const later = entry(new Date(2026, 11, 13, 9), new Date(2026, 11, 20, 9), 'later');
    const instant = entry(new Date(2026, 11, 11, 9), new Date(2026, 11, 11, 9), 'instant');
    const open = entry(new Date(2026, 11, 12, 9), undefined, 'open');
    const byDay = entriesByDay([overnight, toMidnight, earlier, later, instant, open], days);
    const ids = (key: string) => (byDay.get(key as ReturnType<typeof dayKey>) ?? []).map(item => item.id);
    expect(ids('2026-12-07')).toEqual(['earlier']);
    expect(ids('2026-12-08')).toEqual(['earlier']);
    expect(ids('2026-12-09')).toEqual(['overnight', 'toMidnight']);
    // Ending at midnight is not on the day that midnight starts.
    expect(ids('2026-12-10')).toEqual(['overnight']);
    expect(ids('2026-12-11')).toEqual(['instant']);
    expect(ids('2026-12-12')).toEqual(['open']);
    expect(ids('2026-12-13')).toEqual(['later']);
    expect([...byDay.keys()]).not.toContain('2026-12-01');
    // Without the days, each is on its start day alone.
    expect(entriesByDay([overnight]).get('2026-12-10' as ReturnType<typeof dayKey>)).toBeUndefined();
    // A date entry is on its last day too.
    const due = entryFromRow(dueOn, {id: 'due', name: 'due', version: 1, [VALUE_KEY]: '2026-12-06', [END_KEY]: '2026-12-08'});
    const dueDays = entriesByDay(due ? [due] : [], days);
    expect([...dueDays.keys()]).toEqual(['2026-12-07', '2026-12-08']);
  });

  it('run from midnight on the days they carry on into', () => {
    const overnight = entry(new Date(2026, 11, 9, 18), new Date(2026, 11, 10, 1, 30));
    const next = new Date(2026, 11, 10);
    expect(continues(overnight, next)).toBe(true);
    expect(continues(overnight, new Date(2026, 11, 9))).toBe(false);
    expect(firstHour(overnight, next)).toBe(0);
    expect(firstHour(overnight)).toBe(18);
    expect(timedPlace(overnight, next)).toEqual({offset: 0, length: 1.5});
    expect(hoursCovered(overnight, next)).toBe(2);
    const long = entry(new Date(2026, 11, 8, 9), new Date(2026, 11, 11, 9));
    expect(timedPlace(long, next)).toEqual({offset: 0, length: 24});
    // On the day it carries on into, it shares lanes with what it overlaps there.
    const lanes = timedLanes([overnight, entry(new Date(2026, 11, 10, 1), new Date(2026, 11, 10, 2), 'early'), entry(new Date(2026, 11, 10, 9), new Date(2026, 11, 10, 10), 'late')], next);
    expect(lanes.get('vis1')).toEqual({lane: 0, lanes: 2});
    expect(lanes.get('early')).toEqual({lane: 1, lanes: 2});
    expect(lanes.get('late')).toEqual({lane: 0, lanes: 1});
  });

  it('cover the hours from their start to their end, never past midnight', () => {
    expect(hoursCovered(entry(new Date(2026, 11, 9, 9)))).toBe(1);
    expect(hoursCovered(entry(new Date(2026, 11, 9, 9), new Date(2026, 11, 9, 10)))).toBe(1);
    expect(hoursCovered(entry(new Date(2026, 11, 9, 9, 30), new Date(2026, 11, 9, 10, 30)))).toBe(2);
    expect(hoursCovered(entry(new Date(2026, 11, 9, 14), new Date(2026, 11, 9, 16, 30)))).toBe(3);
    expect(hoursCovered(entry(new Date(2026, 11, 9, 18), new Date(2026, 11, 10, 1)))).toBe(6);
    expect(hoursCovered(entry(new Date(2026, 11, 9, 9), new Date(2026, 11, 9, 9)))).toBe(1);
  });

  it('sit at their start minute and are as tall as they are long', () => {
    expect(timedPlace(entry(new Date(2026, 11, 9, 9, 30), new Date(2026, 11, 9, 10, 30)))).toEqual({offset: 0.5, length: 1});
    expect(timedPlace(entry(new Date(2026, 11, 9, 14), new Date(2026, 11, 9, 16, 30)))).toEqual({offset: 0, length: 2.5});
    expect(timedPlace(entry(new Date(2026, 11, 9, 18), new Date(2026, 11, 10, 1)))).toEqual({offset: 0, length: 6});
    expect(timedPlace(entry(new Date(2026, 11, 9, 9), new Date(2026, 11, 9, 9, 10)))).toEqual({offset: 0, length: 0.5});
    expect(timedPlace(entry(new Date(2026, 11, 9, 9, 15)))).toEqual({offset: 0, length: 1});
  });

  it('are as tall as the hour rows they cover on the local clock, across a clock change', () => {
    // Paris skips 02:00 to 03:00 on 29 March and repeats it on 25 October; the grid has a row for each local hour.
    expect(timedPlace(entry(new Date(2026, 2, 29, 1, 30), new Date(2026, 2, 29, 3, 30)))).toEqual({offset: 0.5, length: 2});
    expect(timedPlace(entry(new Date(2026, 9, 25, 1, 30), new Date(2026, 9, 25, 3, 30)))).toEqual({offset: 0.5, length: 2});
  });

  it('share no lane when one ends as the next starts within the hour', () => {
    const lanes = timedLanes([
      entry(new Date(2026, 11, 9, 9), new Date(2026, 11, 9, 9, 30), 'a'),
      entry(new Date(2026, 11, 9, 9, 30), new Date(2026, 11, 9, 10), 'b'),
      entry(new Date(2026, 11, 9, 9, 45), new Date(2026, 11, 9, 10, 15), 'c'),
    ]);
    expect(lanes.get('a')).toEqual({lane: 0, lanes: 1});
    expect(lanes.get('b')).toEqual({lane: 0, lanes: 2});
    expect(lanes.get('c')).toEqual({lane: 1, lanes: 2});
  });

  it('sit side by side only where they overlap', () => {
    const lanes = timedLanes([
      entry(new Date(2026, 11, 9, 9), new Date(2026, 11, 9, 11), 'a'),
      entry(new Date(2026, 11, 9, 10), new Date(2026, 11, 9, 11), 'b'),
      entry(new Date(2026, 11, 9, 11), new Date(2026, 11, 9, 12), 'c'),
      entry(new Date(2026, 11, 9, 14), undefined, 'd'),
      entry(new Date(2026, 11, 9, 15), new Date(2026, 11, 9, 17), 'e'),
      entry(new Date(2026, 11, 9, 16), new Date(2026, 11, 9, 17), 'f'),
      entry(new Date(2026, 11, 9, 16), new Date(2026, 11, 9, 18), 'g'),
    ]);
    expect(lanes.get('a')).toEqual({lane: 0, lanes: 2});
    expect(lanes.get('b')).toEqual({lane: 1, lanes: 2});
    // c starts as a and b end, so it overlaps nothing and has the whole width.
    expect(lanes.get('c')).toEqual({lane: 0, lanes: 1});
    expect(lanes.get('d')).toEqual({lane: 0, lanes: 1});
    // Three at 16:00: each its own lane.
    expect([lanes.get('e'), lanes.get('f'), lanes.get('g')]).toEqual([{lane: 0, lanes: 3}, {lane: 1, lanes: 3}, {lane: 2, lanes: 3}]);
  });
});
