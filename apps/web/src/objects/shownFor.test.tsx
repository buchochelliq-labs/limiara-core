// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {renderToStaticMarkup} from 'react-dom/server';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, fieldFromApi, isShown, type ObjectDescription, type ObjectField, type ObjectRecord} from './api';
import {RecordForm} from './ObjectPages';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;

function field(apiName: string, label: string, extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type: 'text', origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

const kind = field('custom:kind', 'Kind', {type: 'picklist', options: [{value: 'home', label: 'Home', active: true, default: true}, {value: 'business', label: 'Business', active: true, default: false}]});
const company = field('custom:company', 'Company name', {required: true, shownFor: {field: 'custom:kind', values: ['business']}});
const site: ObjectDescription = {
  apiName: 'custom:site', label: 'Site', pluralLabel: 'Sites', description: null, origin: 'workspace', keyPrefix: '000', nameLabel: 'Site name', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, notesEnabled: true, pathField: null, version: 1,
  access: {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false},
  fields: [kind, company],
};

function record(values: Record<string, unknown>): ObjectRecord {
  return {id: '0000000000000001', name: 'Rua Augusta 100', owner: null, createdAt: '2026-12-01T09:00:00Z', createdBy: null, updatedAt: '2026-12-01T09:00:00Z', updatedBy: null, version: 1, isDeleted: false, archivedAt: null, values, related: {}};
}

describe('fields shown for some picklist values (ADR 0045 E5)', () => {
  it('reads shown_for from the API and leaves out a malformed one', () => {
    const base = {api_name: 'custom:company', label: 'Company name', description: null, field_type: 'text' as const, origin: 'workspace' as const, required: true, unique: false, indexed: false, reference_object: null, delete_behaviour: null, version: 1};
    expect(fieldFromApi({...base, shown_for: {field: 'custom:kind', values: ['business', 3]}}).shownFor).toEqual({field: 'custom:kind', values: ['business']});
    expect(fieldFromApi({...base, shown_for: 'business'}).shownFor).toBeNull();
    expect(fieldFromApi(base).shownFor).toBeNull();
  });

  it('shows a field only for the named values, and always when the member cannot read the picklist', () => {
    expect(isShown(site, company, () => 'business')).toBe(true);
    expect(isShown(site, company, () => 'home')).toBe(false);
    expect(isShown(site, company, () => undefined)).toBe(false);
    expect(isShown(site, kind, () => undefined)).toBe(true);
    const unreadable = {...site, fields: [{...kind, access: {read: false, edit: false}}, company]};
    expect(isShown(unreadable, company, () => undefined)).toBe(true);
  });

  it('leaves the field out of the form for other values', () => {
    const form = (values: Record<string, unknown>) => renderToStaticMarkup(<RecordForm client={createFixtureObjectsClient()} object={site} record={record(values)} onCancel={noop} onSaved={noop} />);
    expect(form({'custom:kind': 'home', 'custom:company': 'Silva Lda'})).not.toContain('Company name');
    expect(form({'custom:kind': 'business'})).toContain('Company name');
  });

  describe('while editing', () => {
    let container: HTMLDivElement;
    let root: Root;
    beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); });
    afterEach(() => { act(() => root.unmount()); container.remove(); });

    it('follows the picklist and sends only what it shows', async () => {
      const client = createFixtureObjectsClient();
      const created = vi.fn(async (_: string, values: Record<string, unknown>) => record(values));
      client.createRecord = created;
      await act(async () => { root.render(<RecordForm client={client} object={site} onCancel={noop} onSaved={noop} />); });
      const labels = () => [...container.querySelectorAll('label')].map(label => label.textContent ?? '');
      // A new site starts as a home, the picklist's default.
      expect(labels().some(label => label.includes('Company name'))).toBe(false);
      const select = container.querySelector('select');
      if (!select) throw new Error('no kind picker');
      await act(async () => { select.value = 'business'; select.dispatchEvent(new Event('change', {bubbles: true})); });
      const input = [...container.querySelectorAll('label')].find(label => (label.textContent ?? '').includes('Company name'))?.control;
      if (!(input instanceof HTMLInputElement)) throw new Error('no company input');
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
        setter?.call(input, 'Silva Lda');
        input.dispatchEvent(new Event('input', {bubbles: true}));
      });
      // Back to a home: the company name is no longer shown, nor sent.
      await act(async () => { select.value = 'home'; select.dispatchEvent(new Event('change', {bubbles: true})); });
      expect(labels().some(label => label.includes('Company name'))).toBe(false);
      const name = container.querySelector('input');
      if (!(name instanceof HTMLInputElement)) throw new Error('no name input');
      await act(async () => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
        setter?.call(name, 'Flat');
        name.dispatchEvent(new Event('input', {bubbles: true}));
      });
      await act(async () => { container.querySelector('form')?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
      expect(created).toHaveBeenCalledTimes(1);
      expect(created.mock.calls[0]?.[1]).toEqual({name: 'Flat', 'custom:kind': 'home'});
    });
  });
});
