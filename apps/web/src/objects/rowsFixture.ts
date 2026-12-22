// An in-memory object whose list rows offer every swipe action, for the
// record rows' tests and offline previews: a phone number, an address, a
// path field with one positive closing value and a declared schedule, a
// start and an end.
// Writes change the fixture's records, with versions, as the engine would.

import {createFixtureObjectsClient, ObjectsApiError, type ObjectAccess, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';

export const ROWS_OBJECT = 'custom:appointment';
export const ROWS_PHONE = 'custom:client_phone';
export const ROWS_ADDRESS = 'custom:site_address';
export const ROWS_STATUS = 'custom:status';
export const ROWS_STARTS = 'custom:starts_at';
export const ROWS_ENDS = 'custom:ends_at';

const field = (apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField =>
  ({apiName, label, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra});

const fullAccess: ObjectAccess = {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true};

export function rowsFixtureObject(access: Partial<ObjectAccess> = {}): ObjectDescription {
  return {
    apiName: ROWS_OBJECT, label: 'Appointment', pluralLabel: 'Appointments', description: null, origin: 'workspace', keyPrefix: 'apt', nameLabel: 'Title', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: true, notesEnabled: true,
    pathField: ROWS_STATUS, calendarStart: ROWS_STARTS, calendarEnd: ROWS_ENDS, version: 1, access: {...fullAccess, ...access},
    fields: [
      field(ROWS_STATUS, 'Status', 'picklist', {required: true, options: [
        {value: 'scheduled', label: 'Scheduled', active: true, default: true, outcome: 'open'},
        {value: 'next', label: 'Next', active: true, default: false, outcome: 'open'},
        {value: 'done', label: 'Done', active: true, default: false, outcome: 'positive'},
        {value: 'cancelled', label: 'Cancelled', active: true, default: false, outcome: 'negative'},
      ]}),
      field('custom:client_name', 'Client name', 'text'),
      field(ROWS_PHONE, 'Client phone', 'phone'),
      field(ROWS_ADDRESS, 'Site address', 'address'),
      field(ROWS_STARTS, 'Starts at', 'date_time', {indexed: true}),
      field(ROWS_ENDS, 'Ends at', 'date_time'),
    ],
  };
}

const at = (hours: number, minutes = 0) => {
  const today = new Date();
  return new Date(today.getFullYear(), today.getMonth(), today.getDate(), hours, minutes).toISOString();
};

export function rowsFixtureRecords(): ObjectRecord[] {
  const rows: [string, string, string, string | null, Record<string, string>][] = [
    ['Boiler service', 'next', 'Ana Silva', '+351 912 345 678', {line1: 'Rua Augusta 100', locality: 'Lisboa', postcode: '1100-053', country: 'PT'}],
    ['Air-con repair', 'scheduled', 'Rui Costa', '+351 913 222 111', {line1: 'Rua do Carmo 5', locality: 'Lisboa', country: 'PT'}],
    ['Heat pump survey', 'scheduled', 'Inês Ferreira', null, {line1: 'Avenida de Roma 12', locality: 'Lisboa', country: 'PT'}],
    ['Radiator flush', 'scheduled', 'Pedro Alves', '+351 914 555 000', {line1: 'Rua Formosa 40', locality: 'Porto', country: 'PT'}],
    ['Gas safety check', 'done', 'João Pereira', '+351 915 000 999', {line1: 'Estrada de Benfica 300', locality: 'Lisboa', country: 'PT'}],
  ];
  return rows.map(([name, status, client, phone, address], index) => ({
    id: `apt${String(index + 1).padStart(13, '0')}`, name, owner: null, createdAt: at(8), createdBy: null, updatedAt: at(8), updatedBy: null, version: 1, isDeleted: false, archivedAt: null,
    values: {[ROWS_STATUS]: status, 'custom:client_name': client, [ROWS_PHONE]: phone, [ROWS_ADDRESS]: address, [ROWS_STARTS]: at(9 + index * 2, 30), [ROWS_ENDS]: at(10 + index * 2, 30)}, related: {},
  }));
}

export type RowsFixtureOptions = {
  access?: Partial<ObjectAccess>;
  /** Updates fail validation with this detail. */
  rejectUpdates?: string;
};

/** A fixture engine with the rows object; every other call goes to the fixture engine. */
export function createRowsFixtureClient(options: RowsFixtureOptions = {}): ObjectsClient {
  const base = createFixtureObjectsClient();
  const object = rowsFixtureObject(options.access);
  let records = rowsFixtureRecords();
  const find = (id: string, version: number) => {
    const found = records.find(record => record.id === id);
    if (!found) throw new ObjectsApiError('missing', 'records.not_found');
    if (found.version !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
    return found;
  };
  return {
    ...base,
    async describe(apiName, signal) {
      return apiName === ROWS_OBJECT ? structuredClone(object) : base.describe(apiName, signal);
    },
    async listRecords(apiName, query, signal) {
      if (apiName !== ROWS_OBJECT) return base.listRecords(apiName, query, signal);
      return {records: structuredClone(records.filter(record => !record.isDeleted)), nextCursor: null};
    },
    async getRecord(apiName, id, signal) {
      if (apiName !== ROWS_OBJECT) return base.getRecord(apiName, id, signal);
      const found = records.find(record => record.id === id);
      if (!found) throw new ObjectsApiError('missing', 'records.not_found');
      return structuredClone(found);
    },
    async updateRecord(apiName, id, version, values) {
      if (apiName !== ROWS_OBJECT) return base.updateRecord(apiName, id, version, values);
      if (options.rejectUpdates) throw new ObjectsApiError('invalid', 'records.validation_failed', [{field: '', code: 'validation_rule', detail: options.rejectUpdates}]);
      const found = find(id, version);
      const saved = {...found, version: found.version + 1, values: {...found.values, ...values}};
      records = records.map(record => record.id === id ? saved : record);
      return structuredClone(saved);
    },
    async deleteRecord(apiName, id, version) {
      if (apiName !== ROWS_OBJECT) return base.deleteRecord(apiName, id, version);
      const found = find(id, version);
      const deleted = {...found, isDeleted: true, version: found.version + 1};
      records = records.map(record => record.id === id ? deleted : record);
      return structuredClone(deleted);
    },
  };
}
