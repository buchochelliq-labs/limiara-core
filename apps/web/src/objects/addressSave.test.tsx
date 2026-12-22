// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord} from './api';
import {RecordForm} from './ObjectPages';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const home: ObjectField = {apiName: 'custom:home', label: 'Site address', description: null, type: 'address', origin: 'workspace', required: false, unique: false, indexed: true, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1};
const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const site = {apiName: 'custom:site', label: 'Site', pluralLabel: 'Sites', description: null, origin: 'workspace', keyPrefix: '002', nameLabel: 'Name', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, version: 1, access, fields: [home]} as ObjectDescription;
// The server knows a part this version of the app does not.
const stored = {line1: 'Rua das Flores 12', locality: 'Lisboa', country: 'PT', annex: 'B'};
const record = {id: '0020000000000001', name: 'Campus', owner: null, createdAt: '2026-11-20T10:00:00Z', createdBy: null, updatedAt: '2026-11-20T10:00:00Z', updatedBy: null, version: 1, isDeleted: false, archivedAt: null, values: {'custom:home': stored}, related: {}} as unknown as ObjectRecord;

let host: HTMLDivElement;
let root: Root;

beforeEach(() => {
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

async function typeInto(element: HTMLInputElement, text: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(element, text);
    element.dispatchEvent(new Event('input', {bubbles: true}));
  });
}

const submit = async () => {
  await act(async () => { host.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
};

describe('saving an address that carries a part the engine refuses', () => {
  it('drops the carried part, says so in words, and saves the next time', async () => {
    const sent: unknown[] = [];
    const updateRecord = vi.fn(async (_object: string, _id: string, _version: number, values: Record<string, unknown>) => {
      sent.push(values['custom:home']);
      const address = values['custom:home'] as Record<string, unknown>;
      // An engine older than the part: it refuses the key, as the device's own engine does.
      if ('annex' in address) throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:home', code: 'records.address_part_unknown', detail: 'annex is not part of an address; use building, unit'}]);
      return {...record, version: 2, values: {'custom:home': address}} as ObjectRecord;
    });
    const onSaved = vi.fn();
    await act(async () => root.render(<RecordForm client={{...createFixtureObjectsClient(), updateRecord}} object={site} record={record} onCancel={() => undefined} onSaved={onSaved} />));
    await typeInto(host.querySelector('input[name="line1"]') as HTMLInputElement, 'Rua das Flores 14');
    await submit();
    expect(sent[0]).toEqual({...stored, line1: 'Rua das Flores 14'});
    expect(onSaved).not.toHaveBeenCalled();
    expect(host.textContent).toContain('Part of this address cannot be kept by this version of the app and was left out. Save again.');
    expect(host.textContent).not.toContain('annex is not part of an address');
    await submit();
    expect(sent[1]).toEqual({line1: 'Rua das Flores 14', locality: 'Lisboa', country: 'PT'});
    expect(onSaved).toHaveBeenCalledTimes(1);
  });
});
