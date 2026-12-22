// An in-memory object with date and date-time fields for the calendar view's
// tests and offline previews (#357). Its `query` answers only the range
// query the calendar sends; every other call goes to the fixture engine.

import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type QueryResult} from './api';
import {dayKey, END_KEY, VALUE_KEY} from './calendarRange';

export const VISIT = 'custom:visit';
export const STARTS_AT = 'custom:starts_at';
export const DUE_ON = 'custom:due_on';
export const ENDS_AT = 'custom:ends_at';

type CalendarFixtureOptions = {
  /** The day the records are placed around, at local midnight. */
  today: Date;
  /** Leaves out every record. */
  empty?: boolean;
  /** The member may read but not change the date fields (G5). */
  readOnly?: boolean;
  /** The query is refused, or fails. */
  queryFails?: 'denied' | 'unavailable';
  /** Updates fail validation with this detail. */
  rejectUpdates?: string;
  /** Visits declare where they end (`calendar_start` and `calendar_end`); `'readOnly'` makes the end read-only for the member, `'hidden'` unreadable. */
  ends?: true | 'readOnly' | 'hidden';
};

const field = (apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField =>
  ({apiName, label, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra});

export function calendarFixtureObject(readOnly = false, ends?: CalendarFixtureOptions['ends']): ObjectDescription {
  const access = readOnly ? {read: true, edit: false} : {read: true, edit: true};
  // Field-level security leaves an unreadable end out of the description, and the object's calendar_end with it.
  const end = ends && ends !== 'hidden' ? [field(ENDS_AT, 'Ends at', 'date_time', {indexed: true, access: ends === 'readOnly' ? {read: true, edit: false} : access})] : [];
  return {
    ...(ends ? {calendarStart: STARTS_AT} : {}),
    ...(ends && ends !== 'hidden' ? {calendarEnd: ENDS_AT} : {}),
    apiName: VISIT, label: 'Visit', pluralLabel: 'Visits', description: 'Site visits', origin: 'workspace', keyPrefix: 'vis', nameLabel: 'Subject', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: true, notesEnabled: true, pathField: null, version: 1,
    access: {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true},
    fields: [
      field(STARTS_AT, 'Starts at', 'date_time', {indexed: true, access}),
      field(DUE_ON, 'Report due', 'date', {indexed: true, access}),
      field('custom:site', 'Site', 'text'),
      ...end,
    ],
  };
}

// Date-times as the server spells them, with six fractional digits.
const serverInstant = (iso: string) => iso.replace(/\.(\d{3})Z$/, '.$1000Z');
const at = (today: Date, days: number, hours: number, minutes = 0) => serverInstant(new Date(today.getFullYear(), today.getMonth(), today.getDate() + days, hours, minutes).toISOString());
const on = (today: Date, days: number) => dayKey(new Date(today.getFullYear(), today.getMonth(), today.getDate() + days));

function seed(today: Date): ObjectRecord[] {
  // Each visit lasts an hour, but the heat pump install runs to 16:30 and the Bastille check past midnight.
  const rows: [string, string, string, string?][] = [
    ['Boiler service, Rue Lepic', at(today, 0, 9, 30), on(today, 2)],
    ['Heat pump install, Delacroix', at(today, 0, 14), on(today, 3), at(today, 0, 16, 30)],
    ['Annual inspection, Moulin school', at(today, 1, 8), on(today, 1)],
    ['Leak follow-up, Gare du Nord', at(today, 2, 11, 15), on(today, 4)],
    ['Commissioning visit, Parc Monceau', at(today, -2, 10), on(today, -1)],
    ['Filter replacement, Hôtel Marais', at(today, 3, 16, 45), on(today, 5)],
    ['Safety audit, Atelier 12', at(today, 6, 9), on(today, 8)],
    ['Warranty check, Les Halles', at(today, 0, 17), on(today, 0)],
    ['Quarterly check, Bastille', at(today, 0, 18), on(today, 0), at(today, 1, 1)],
    ['Radiator bleed, Opéra', at(today, 9, 13), on(today, 10)],
    ['Thermostat swap, Pigalle', at(today, -6, 15, 30), on(today, -5)],
  ];
  return rows.map(([name, starts, due, ends], index) => ({
    id: `vis${String(index + 1).padStart(13, '0')}`, name, owner: null, createdAt: at(today, -30, 9), createdBy: null, updatedAt: at(today, -1, 9), updatedBy: null, version: 1, isDeleted: false, archivedAt: null,
    values: {[STARTS_AT]: starts, [DUE_ON]: due, [ENDS_AT]: ends ?? serverInstant(new Date(Date.parse(starts) + 3_600_000).toISOString()), 'custom:site': name.split(', ')[1] ?? ''}, related: {},
  }));
}

/** A fixture engine whose Visits object a calendar can show; `query` answers the calendar's range query. */
export function createCalendarFixtureClient(options: CalendarFixtureOptions): ObjectsClient {
  const base = createFixtureObjectsClient();
  const records = options.empty ? [] : seed(options.today);
  const object = calendarFixtureObject(options.readOnly, options.ends);
  return {
    ...base,
    async describe(apiName, signal) {
      return apiName === VISIT ? structuredClone(object) : base.describe(apiName, signal);
    },
    async listRecords(apiName, query, signal) {
      if (apiName !== VISIT) return base.listRecords(apiName, query, signal);
      return {records: structuredClone(records), nextCursor: null};
    },
    async getRecord(apiName, id, signal) {
      const found = records.find(item => item.id === id);
      if (apiName !== VISIT) return base.getRecord(apiName, id, signal);
      if (!found) throw new ObjectsApiError('missing');
      return structuredClone(found);
    },
    async query(q, queryOptions = {}): Promise<QueryResult> {
      if (options.queryFails) throw new ObjectsApiError(options.queryFails);
      // With an end, the start condition carries `OR <end> > <range start>`, for entries still going when the range starts.
      const match = /AS calendar_value FROM (\S+) WHERE \(?(\S+) >= (\S+)(?: OR \S+ >=? \S+\))? AND \S+ < (\S+)/.exec(q);
      const withEnd = q.includes(`${ENDS_AT} AS ${END_KEY},`);
      if (!match || match[1] !== VISIT) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'q', code: 'query.syntax', detail: 'this fixture answers only the calendar query'}]);
      const [apiName, from, to] = [match[2] ?? '', match[3] ?? '', match[4] ?? ''];
      const search = /name LIKE '%(.*)%'/.exec(q)?.[1]?.toLowerCase();
      const inRange = (value: unknown) => typeof value === 'string' && (apiName === DUE_ON ? value >= from && value < to : Date.parse(value) >= Date.parse(from) && Date.parse(value) < Date.parse(to));
      const stillGoing = (item: ObjectRecord) => {
        const [startValue, endValue] = [item.values[apiName], item.values[ENDS_AT]];
        return withEnd && typeof startValue === 'string' && typeof endValue === 'string' && Date.parse(startValue) < Date.parse(to) && Date.parse(endValue) > Date.parse(from);
      };
      const matching = records.filter(item => (inRange(item.values[apiName]) || stillGoing(item)) && (!search || item.name.toLowerCase().includes(search)))
        .sort((a, b) => String(a.values[apiName]).localeCompare(String(b.values[apiName])));
      const start = queryOptions.cursor ? Number(queryOptions.cursor) : 0;
      const size = queryOptions.pageSize ?? 200;
      const page = matching.slice(start, start + size);
      return {
        object: VISIT,
        columns: [{key: 'name', type: 'text'}, {key: 'version', type: 'number'}, {key: VALUE_KEY, type: apiName === DUE_ON ? 'date' : 'date_time'}],
        rows: page.map(item => ({id: item.id, name: item.name, version: item.version, [VALUE_KEY]: item.values[apiName], ...(withEnd ? {[END_KEY]: item.values[ENDS_AT]} : {})})),
        nextCursor: start + size < matching.length ? String(start + size) : null,
      };
    },
    async updateRecord(apiName, id, version, values) {
      if (apiName !== VISIT) return base.updateRecord(apiName, id, version, values);
      const found = records.find(item => item.id === id);
      if (!found) throw new ObjectsApiError('missing');
      if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      if (options.readOnly) throw new ObjectsApiError('denied', 'records.field_read_only');
      if (options.rejectUpdates) throw new ObjectsApiError('invalid', 'validation.failed', [{field: Object.keys(values)[0] ?? '', code: 'rules.failed', detail: options.rejectUpdates}]);
      found.values = {...found.values, ...Object.fromEntries(Object.entries(values).map(([key, value]) => [key, (key === STARTS_AT || key === ENDS_AT) && typeof value === 'string' ? serverInstant(value) : value]))};
      found.version += 1;
      return structuredClone(found);
    },
  };
}
