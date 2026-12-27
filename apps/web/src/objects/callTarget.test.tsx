// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {ObjectsApiError, type ObjectAccess, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {ownPhone, RELATED_CALL_LIMIT, relatedTargets, telHref, useCallTarget, type CallTarget} from './callTarget';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access: ObjectAccess = {read: true, create: true, edit: true, delete: true, view_all: true, modify_all: true};
const field = (apiName: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField =>
  ({apiName, label: apiName, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra});
const object = (apiName: string, fields: ObjectField[]): ObjectDescription =>
  ({apiName, label: apiName, pluralLabel: apiName, description: null, origin: 'workspace', keyPrefix: 'abc', nameLabel: 'Name', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, pathField: null, calendarStart: null, calendarEnd: null,
    notesEnabled: true, version: 1, access, fields});
const record = (id: string, name: string, values: Record<string, unknown>, extra: Partial<ObjectRecord> = {}): ObjectRecord =>
  ({id, name, owner: null, createdAt: '2026-12-01T09:00:00Z', createdBy: null, updatedAt: '2026-12-01T09:00:00Z', updatedBy: null, version: 1, isDeleted: false, archivedAt: null, values, related: {}, ...extra});
// A field the member may not read (G5).
const hidden: Partial<ObjectField> = {access: {read: false, edit: false}} as Partial<ObjectField>;

const job = object('custom:job', [
  field('custom:customer', 'related_to'),
  field('custom:site', 'lookup', {referenceObject: 'custom:site'}),
]);
const person = object('custom:person', [field('custom:mobile', 'phone'), field('custom:office', 'phone')]);
const site = object('custom:site', [field('custom:site_phone', 'phone')]);

describe('own phone', () => {
  it('keeps the plus and the digits', () => {
    expect(telHref('+351 912 345 678')).toBe('tel:+351912345678');
    expect(telHref('no digits')).toBeNull();
    expect(telHref({masked: '•••'})).toBeNull();
  });

  it('takes the first phone with digits, in field order', () => {
    expect(ownPhone(person, record('p1', 'Ana', {'custom:mobile': '', 'custom:office': '+351 210 000 000'}))?.href).toBe('tel:+351210000000');
    expect(ownPhone(person, record('p1', 'Ana', {}))).toBeNull();
  });

  it('skips a phone field the member may not read', () => {
    const guarded = object('custom:person', [field('custom:mobile', 'phone', hidden), field('custom:office', 'phone')]);
    expect(ownPhone(guarded, record('p1', 'Ana', {'custom:mobile': '+351 912 000 000', 'custom:office': '+351 210 000 000'}))?.href).toBe('tel:+351210000000');
  });
});

describe('related targets', () => {
  it('lists the records a job points to, with each related-to target named only when readable', () => {
    const targets = relatedTargets(job, record('j1', 'Boiler', {'custom:customer': 'p1', 'custom:site': 's1'}, {related: {p1: 'Ana Costa', s1: 'Rua das Flores'}, relatedObjects: {p1: 'custom:person'}}));
    expect(targets.map(target => [target.objectApiName, target.id, target.name])).toEqual([['custom:person', 'p1', 'Ana Costa'], ['custom:site', 's1', 'Rua das Flores']]);
    // Without a readable target object, a related-to value is passed over.
    expect(relatedTargets(job, record('j1', 'Boiler', {'custom:customer': 'p1'})).length).toBe(0);
  });

  it('skips reference fields the member may not read, and stops at the limit', () => {
    const guarded = object('custom:job', [field('custom:site', 'lookup', {referenceObject: 'custom:site', ...hidden})]);
    expect(relatedTargets(guarded, record('j1', 'Boiler', {'custom:site': 's1'}))).toEqual([]);
    const many = object('custom:job', Array.from({length: 5}, (_, index) => field(`custom:l${index}`, 'lookup', {referenceObject: 'custom:site'})));
    const values = Object.fromEntries(Array.from({length: 5}, (_, index) => [`custom:l${index}`, `s${index}`]));
    expect(relatedTargets(many, record('j1', 'Boiler', values)).length).toBe(RELATED_CALL_LIMIT);
  });
});

describe('the page call target', () => {
  let container: HTMLDivElement;
  let root: Root;
  let seen: CallTarget | null = null;
  beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); seen = null; });
  afterEach(() => { act(() => root.unmount()); container.remove(); });

  function Probe({client, of, at}: {client: ObjectsClient; of: ObjectDescription; at: ObjectRecord}) {
    seen = useCallTarget(client, of, at);
    return null;
  }
  const client = (records: Record<string, ObjectRecord | 'forbidden'>): ObjectsClient => ({
    describe: vi.fn(async (apiName: string) => ({'custom:job': job, 'custom:person': person, 'custom:site': site} as Record<string, ObjectDescription>)[apiName]!),
    getRecord: vi.fn(async (_: string, id: string) => {
      const found = records[id];
      if (found === 'forbidden' || !found) throw new ObjectsApiError('denied', 'records.forbidden');
      return found;
    }),
  } as unknown as ObjectsClient);
  const render = async (api: ObjectsClient, of: ObjectDescription, at: ObjectRecord) => {
    await act(async () => { root.render(<Probe client={api} of={of} at={at} />); });
    await act(async () => { await Promise.resolve(); });
  };

  it('calls the record itself without asking the server', async () => {
    const api = client({});
    await render(api, person, record('p1', 'Ana Costa', {'custom:mobile': '+351 912 000 000'}));
    expect(seen).toEqual({href: 'tel:+351912000000', name: 'Ana Costa', own: true});
    expect(api.getRecord).not.toHaveBeenCalled();
  });

  it('calls a job\'s customer, looked up as the member', async () => {
    const api = client({p1: record('p1', 'Ana Costa', {'custom:mobile': '+351 912 000 000'})});
    await render(api, job, record('j1', 'Boiler', {'custom:customer': 'p1'}, {related: {p1: 'Ana Costa'}, relatedObjects: {p1: 'custom:person'}}));
    expect(seen).toEqual({href: 'tel:+351912000000', name: 'Ana Costa', own: false});
  });

  it('passes over a related record the member may not read, and offers the next', async () => {
    const api = client({p1: 'forbidden', s1: record('s1', 'Rua das Flores', {'custom:site_phone': '+351 210 000 000'})});
    await render(api, job, record('j1', 'Boiler', {'custom:customer': 'p1', 'custom:site': 's1'}, {related: {p1: 'Ana Costa', s1: 'Rua das Flores'}, relatedObjects: {p1: 'custom:person'}}));
    expect(seen).toEqual({href: 'tel:+351210000000', name: 'Rua das Flores', own: false});
  });

  it('looks at no more related records than the limit, and not behind them', async () => {
    const many = object('custom:job', Array.from({length: 5}, (_, index) => field(`custom:l${index}`, 'lookup', {referenceObject: 'custom:job'})));
    const values = Object.fromEntries(Array.from({length: 5}, (_, index) => [`custom:l${index}`, `s${index}`]));
    const behind = record('s0', 'Boiler', {'custom:customer': 'p1'}, {relatedObjects: {p1: 'custom:person'}});
    const api = client({s0: behind, p1: record('p1', 'Ana Costa', {'custom:mobile': '+351 912 000 000'})});
    await render(api, many, record('j1', 'Boiler', values));
    expect(vi.mocked(api.getRecord).mock.calls.map(([, id]) => id)).toEqual(['s0', 's1', 's2']);
    expect(seen).toBeNull();
  });

  describe('of an object whose plugin says whom to call', () => {
    const declared: ObjectDescription = {...object('platform.work:job', [field('platform.work:phone', 'phone')]), origin: 'plugin'};
    const typed = (id: string) => record(id, 'Boiler', {'platform.work:phone': '+351 912 345 678'});
    const asking = (recordCall: ObjectsClient['recordCall']) => ({...client({}), recordCall: vi.fn(recordCall)}) as ObjectsClient;

    it('calls whom the engine answers, never the number typed on the record', async () => {
      const api = asking(async () => ({declared: true, call: {number: '+351914222333', name: 'João Pereira'}}));
      await render(api, declared, typed('j1'));
      expect(seen).toEqual({href: 'tel:+351914222333', name: 'João Pereira', own: false});
      expect(vi.mocked(api.recordCall!).mock.calls[0]?.slice(0, 2)).toEqual(['platform.work:job', 'j1']);
      // One without a name says the number.
      await render(asking(async () => ({declared: true, call: {number: '+351914222333'}})), declared, typed('j1'));
      expect(seen).toEqual({href: 'tel:+351914222333', name: '+351914222333', own: false});
    });

    it('offers none while it asks, when it answers none, and when it cannot answer', async () => {
      await render(asking(() => new Promise(() => undefined)), declared, typed('j1'));
      expect(seen).toBeNull();
      await render(asking(async () => ({declared: true, call: null})), declared, typed('j1'));
      expect(seen).toBeNull();
      await render(asking(async () => { throw new ObjectsApiError('unavailable'); }), declared, typed('j1'));
      expect(seen).toBeNull();
    });

    it('calls the record\'s own number when none is declared, and asks once for its object', async () => {
      const own = {href: 'tel:+351912345678', name: 'Boiler', own: true};
      const api = asking(async () => ({declared: false, call: null}));
      await render(api, declared, typed('j1'));
      expect(seen).toEqual(own);
      await render(api, declared, typed('j2'));
      expect(seen).toEqual(own);
      expect(api.recordCall).toHaveBeenCalledTimes(1);
      // A server from before the route.
      await render(asking(async () => { throw new ObjectsApiError('missing'); }), declared, typed('j1'));
      expect(seen).toEqual(own);
    });

    it('does not take a record that is gone or no longer shared for a server without the route', async () => {
      const api = asking(async (_, id) => {
        if (id === 'j1') throw new ObjectsApiError('missing', 'resource.unavailable');
        return {declared: true, call: {number: '+351914222333', name: 'João Pereira'}};
      });
      await render(api, declared, typed('j1'));
      expect(seen).toBeNull();
      // The next record is still asked about, and its own number is not called.
      await render(api, declared, typed('j2'));
      expect(seen).toEqual({href: 'tel:+351914222333', name: 'João Pereira', own: false});
    });

    it('does not ask about an object the workspace made', async () => {
      const api = asking(async () => ({declared: false, call: null}));
      await render(api, person, record('p1', 'Ana Costa', {'custom:mobile': '+351 912 000 000'}));
      expect(seen?.own).toBe(true);
      expect(api.recordCall).not.toHaveBeenCalled();
    });
  });

  it('offers nothing when no related record has a phone', async () => {
    const api = client({p1: record('p1', 'Ana Costa', {})});
    await render(api, job, record('j1', 'Boiler', {'custom:customer': 'p1'}, {related: {p1: 'Ana Costa'}, relatedObjects: {p1: 'custom:person'}}));
    expect(seen).toBeNull();
  });
});
