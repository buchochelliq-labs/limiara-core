// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapMissing, type MapPin, type MapPosition, type MapUnread, type MapView} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {LanguageProvider} from '../i18n';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {createAddressLookupClient} from '../workspace/addressLookup';
import type {ObjectDescription, ObjectField} from '../objects/api';
import type {AppCardContribution} from '../shell/types';
import {cardBodyFromApi, createDashboardCardsApiClient, DashboardCardsError, type CardBody, type DashboardCardsClient} from './api';
import {TodayCards} from './TodayCards';
import {insideSentence, stopsOf} from './TodayMap';
import type {ShownRecord} from './format';
import portuguese from '../locales/pt.json';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const stop = 'acme.rounds:stop';
const field = (apiName: string, type: ObjectField['type'], options: ObjectField['options'] = []): ObjectField => ({apiName, label: apiName, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options, referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1});
const option = (value: string, label: string, outcome?: 'positive' | 'negative') => ({value, label, active: true, default: false, ...(outcome ? {outcome} : {})});
const description = {
  apiName: stop, label: 'Stop', pluralLabel: 'Stops', description: null, origin: 'plugin', keyPrefix: 'stp', nameLabel: 'Stop', inNavigation: true, sharingModel: 'private', grantHierarchy: true, trackHistory: false, notesEnabled: true, pathField: null, access: {read: true, create: true, edit: true, delete: false, view_all: false, modify_all: false}, version: 1,
  fields: [field('status', 'picklist', [option('planned', 'Planned'), option('done', 'Done', 'positive'), option('dropped', 'Dropped', 'negative')]), field('starts', 'date_time')],
} as ObjectDescription;

const at = (hour: number) => { const day = new Date(); day.setHours(hour, 30, 0, 0); return day.toISOString(); };
const row = (id: string, name: string, status: string, hour: number, extra: Record<string, unknown> = {}) => ({
  id, name, route: `/o/${stop}/${id}`, fields: [], address: {line1: `Rua ${name} 1`, locality: 'Lisboa', country: 'PT', latitude: 38.7, longitude: -9.1},
  map: {starts: at(hour), ends: at(hour + 1), status}, through: [{key: 'client', label: 'Client', type: 'text', value: `Client of ${name}`}], ...extra,
});
const answer = (records: unknown[]): CardBody => cardBodyFromApi({presentation: 'list', records, map: {object: stop, address: 'site', starts: 'starts', ends: 'ends', status: 'status'}}, 'list');
const day = () => answer([row('a', 'Boiler', 'done', 9), row('b', 'Leak', 'planned', 10), row('c', 'Tap', 'planned', 13), row('d', 'Quote', 'dropped', 17, {address: {line1: 'Rua Nova 2'}, through: undefined})]);
const card: AppCardContribution = {id: 'acme.rounds:today', plugin: 'acme.rounds', label: 'Today\'s stops', presentation: 'list', route: `/o/${stop}`};

/** The phone: it records what it is asked, and answers taps when told to. */
function phone(options: {available?: boolean; placed?: string[]; position?: MapPosition; refuse?: DeviceMapError; unread?: MapUnread} = {}) {
  let wake: ((answer: MapAnswer | Error) => void) | undefined;
  const log: string[] = [];
  const state = {placed: options.placed ?? ['a', 'b', 'c'], unplaced: ['d'], approximate: [] as string[], missing: {} as Record<string, MapMissing>, refuse: options.refuse, unread: options.unread ?? null as MapUnread | null, next: 1, change: 1, read: 0, pages: new Map<string, number>()};
  const base = (map: number): MapAnswer => ({map, change: state.change, read: state.read, unread: state.unread, placed: state.placed, unplaced: state.unplaced, approximate: state.approximate, missing: state.missing, pictureMissing: false, tapped: null, position: null});
  const client = {
    ways: vi.fn(async () => ({allowed: false, company: 'Mapmakers'})),
    allowWays: vi.fn(async () => undefined),
    available: vi.fn(async () => options.available ?? true),
    show: vi.fn(async (page: string, _object: string, _address: string, pins: readonly MapPin[], _lookup: {approximate: string; retry: boolean}) => {
      log.push(`show ${pins.map(pin => pin.record).join('')}`);
      if (state.refuse) throw state.refuse;
      const map = state.pages.get(page) ?? state.next++;
      state.pages.set(page, map);
      return base(map);
    }),
    view: vi.fn(async (map: number, _turn: number, view: MapView) => { log.push(`view ${map} ${view.selected}`); }),
    next: vi.fn((_map: number, _after: number, signal?: AbortSignal) => new Promise<MapAnswer | null>((resolve, reject) => {
      wake = value => value instanceof Error ? reject(value) : resolve(value);
      signal?.addEventListener('abort', () => reject(new Error('aborted')));
    })),
    route: vi.fn(async () => ({outcome: 'failed' as const})),
    arrival: vi.fn(async () => null),
    position: vi.fn(async (_map: number, shown: boolean): Promise<MapPosition> => shown ? options.position ?? 'shown' : 'off'),
    hide: vi.fn(async (page: string) => { log.push(`hide ${state.pages.get(page) ?? 'unseen'}`); }),
  } satisfies DeviceMapClient;
  const says = async (change: Partial<MapAnswer> | Error) => act(async () => {
    state.change += 1;
    wake?.(change instanceof Error ? change : {...base(1), ...change});
    await new Promise(resolve => setTimeout(resolve, 5));
  });
  /** The phone read the records again after something changed. */
  const changes = async (change: Partial<MapAnswer> = {}) => { state.read += 1; await says(change); };
  return {client, log, state, says, changes};
}

let root: Root | undefined;
let container: HTMLDivElement | undefined;
let online: ReturnType<typeof vi.spyOn>;
beforeEach(() => { online = vi.spyOn(window.navigator, 'onLine', 'get').mockReturnValue(true); });
afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  vi.restoreAllMocks();
});

const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
async function mount(map: DeviceMapClient | null, read: () => CardBody | DashboardCardsError | Promise<CardBody> = day, turnOn?: () => Promise<void>) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  const cards = {card: vi.fn(async () => { const body = read(); if (body instanceof Error) throw body; return body; })} satisfies DashboardCardsClient;
  const onNavigate = vi.fn();
  // Kept the same across renders, as the shell keeps them.
  const list = [card];
  const describe = async () => description;
  const nobody = async () => undefined;
  await act(async () => {
    root?.render(<LanguageProvider><AddressLookupContext.Provider value={{client: createAddressLookupClient(), turnOn}}><DeviceMapContext.Provider value={map}>
      <TodayCards cards={list} client={cards} describe={describe} userName={nobody} onNavigate={onNavigate} />
    </DeviceMapContext.Provider></AddressLookupContext.Provider></LanguageProvider>);
  });
  await settle();
  return {cards, onNavigate};
}
/** Text without the marks that keep a value's direction apart. */
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string | RegExp, within: ParentNode = document) => Array.from(within.querySelectorAll<HTMLElement>('button, a')).find(item => {
  const label = plain(item.getAttribute('aria-label') ?? item.textContent);
  return typeof name === 'string' ? label === name : name.test(label);
});
const press = async (element: HTMLElement | undefined) => { expect(element).toBeDefined(); await act(async () => { element?.click(); }); await settle(); };
const layer = () => document.querySelector<HTMLElement>('.today-map');
const open = () => press(button(/^Map: /));

describe('the Map button', () => {
  it('is on the card only where the phone has a map', async () => {
    await mount(null);
    expect(button(/^Map: /)).toBeUndefined();
    act(() => root?.unmount());
    container?.remove();
    await mount(phone({available: false}).client);
    expect(button(/^Map: /)).toBeUndefined();
    act(() => root?.unmount());
    container?.remove();
    await mount(phone().client);
    expect(button(/^Map: /)).toBeDefined();
  });

  it('is not there when the member may not read what a map needs, nor on an empty day', async () => {
    const {client} = phone();
    await mount(client, () => cardBodyFromApi({presentation: 'list', records: [row('a', 'Boiler', 'done', 9)]}, 'list'));
    expect(button(/^Map: /)).toBeUndefined();
    expect(client.available).not.toHaveBeenCalled();
    act(() => root?.unmount());
    container?.remove();
    await mount(client, () => answer([]));
    expect(button(/^Map: /)).toBeUndefined();
  });
});

describe('the map', () => {
  it('asks the phone to draw the records in order, each as it is, without a name or an address', async () => {
    const {client} = phone();
    await mount(client);
    await open();
    expect(client.show).toHaveBeenCalledTimes(1);
    const [, object, address, pins] = client.show.mock.calls[0]!;
    expect([object, address]).toEqual([stop, 'site']);
    expect(pins.map(pin => [pin.record, pin.look])).toEqual([['a', 'finished'], ['b', 'next'], ['c', 'other'], ['d', 'stopped']]);
    expect(pins[0]!.detail).toMatch(/9:30.*, Done$/);
    expect(pins[1]!.detail).toMatch(/, Next$/);
    expect(JSON.stringify(pins)).not.toMatch(/Boiler|Rua|38\.7/);
  });

  it('lists every record, says which have no position and how many are on the map', async () => {
    await mount(phone().client);
    await open();
    expect(layer()?.querySelector('h2')?.textContent).toBe('Today on the map');
    expect(plain(layer()?.querySelector('.today-map__count')?.textContent)).toBe('3 of 4 stops on the map');
    const rows = Array.from(layer()?.querySelectorAll('[data-stop]') ?? []).map(item => item.textContent);
    expect(rows).toHaveLength(4);
    expect(rows[1]).toContain('Next');
    expect(rows[3]).toContain('No map position for this address');
    expect(rows[3]).toContain('Dropped');
  });

  it('opens a tapped pin\'s record, with the way there and its page, and goes back to its row', async () => {
    const {client, says, log} = phone();
    const {onNavigate} = await mount(client);
    await open();
    await says({tapped: 'b'});
    await settle();
    const text = layer()?.querySelector('.today-map__details')?.textContent ?? '';
    expect(text).toContain('Leak');
    expect(text).toContain('Client of Leak');
    expect(text).toMatch(/2 · .* – .* · Next/);
    expect(document.activeElement?.textContent).toBe('Leak');
    expect(log[log.length - 1]).toBe('view 1 b');
    expect(button('Directions', layer()!)?.getAttribute('href')).toContain('daddr=38.7,-9.1');
    await press(button('Back to the list', layer()!));
    expect((document.activeElement as HTMLElement).dataset.stop).toBe('b');
    expect(log[log.length - 1]).toBe('view 1 null');
    await press(layer()?.querySelector<HTMLElement>('[data-stop="d"]') ?? undefined);
    expect(layer()?.querySelector('.today-map__details')?.textContent).toContain('No map position for this address');
    await press(button('Open stop', layer()!));
    expect(onNavigate).toHaveBeenCalledWith(`/o/${stop}/d`);
  });

  it('ends the phone\'s map when it is left, by the button, by Escape and with the page', async () => {
    const {client, log} = phone();
    await mount(client);
    await open();
    await press(button('Today', layer()!));
    expect(layer()).toBeNull();
    expect(log[log.length - 1]).toBe('hide 1');
    await open();
    await act(async () => { document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    await settle();
    expect(layer()).toBeNull();
    expect(log[log.length - 1]).toBe('hide 2');
    await open();
    act(() => root?.unmount());
    await settle();
    expect(log[log.length - 1]).toBe('hide 3');
  });

  it('ends a map the phone was still drawing when the page left', async () => {
    const {client, log} = phone();
    let finish: ((answer: MapAnswer) => void) | undefined;
    client.show.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    await mount(client);
    await open();
    await press(button('Today', layer()!));
    // At once: the word it was asked for with voids it.
    expect(client.hide.mock.calls).toEqual([[client.show.mock.calls[0]![0]]]);
    await act(async () => { finish?.({map: 9, change: 1, read: 0, unread: null, placed: ['a'], unplaced: [], approximate: [], missing: {}, pictureMissing: false, tapped: null, position: null}); });
    await settle();
    expect(client.hide).toHaveBeenCalledTimes(1);
    expect(log).toEqual(['hide unseen']);
  });

  it('asks for the member\'s position only at their tap, and offers hiding it', async () => {
    const {client} = phone();
    await mount(client);
    await open();
    expect(client.position).not.toHaveBeenCalled();
    await press(button('Show where I am', layer()!));
    expect(client.position).toHaveBeenLastCalledWith(1, true);
    await press(button('Hide where I am', layer()!));
    expect(client.position).toHaveBeenLastCalledWith(1, false);
    expect(button('Show where I am', layer()!)).toBeDefined();
  });

  it('says the member is still shown until the phone says otherwise, and asks one thing at a time', async () => {
    const {client} = phone();
    await mount(client);
    await open();
    await press(button('Show where I am', layer()!));
    let answers: Array<{resolve: (value: MapPosition) => void; reject: (reason: Error) => void}> = [];
    client.position.mockImplementation(() => new Promise((resolve, reject) => { answers.push({resolve, reject}); }));
    await press(button('Hide where I am', layer()!));
    expect(button('Hide where I am', layer()!)).toBeDefined();
    await press(button('Hide where I am', layer()!));
    expect(answers).toHaveLength(1);
    await act(async () => { answers[0]!.reject(new DeviceMapError('failed')); });
    await settle();
    expect(button('Hide where I am', layer()!)).toBeDefined();
    expect(layer()?.querySelector('.today-map__notices')?.textContent).toContain('Your position could not be hidden');
    answers = [];
    await press(button('Hide where I am', layer()!));
    await act(async () => { answers[0]!.resolve('off'); });
    await settle();
    expect(button('Show where I am', layer()!)).toBeDefined();
    expect(layer()?.querySelector('.today-map__notices')?.textContent).toBe('');
  });

  it('says where to change a refused position', async () => {
    await mount(phone({position: 'denied'}).client);
    await open();
    await press(button('Show where I am', layer()!));
    expect(layer()?.textContent).toContain('Allow Location for it in the phone\'s Settings');
    expect(button('Show where I am', layer()!)).toBeDefined();
  });

  it('says plainly that the map may be blank, and keeps the list', async () => {
    online.mockReturnValue(false);
    await mount(phone().client);
    await open();
    expect(layer()?.querySelector('.today-map__notice')?.textContent).toMatch(/^No connection\. The map may be blank/);
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(4);
  });

  it('says the picture is missing when the phone does', async () => {
    const {client, says} = phone();
    await mount(client);
    await open();
    await says({pictureMissing: true});
    expect(layer()?.querySelector('.today-map__notice')?.textContent).toContain('could not be loaded');
  });

  it('takes the names off the screen while the workspace is locked, and tries again', async () => {
    const device = phone({unread: 'locked'});
    await mount(device.client);
    await open();
    expect(layer()?.querySelector('[role="alert"]')?.textContent).toContain('locked until this phone syncs');
    expect(layer()?.textContent).not.toMatch(/Leak|Rua/);
    expect(button('Show where I am', layer()!)).toBeUndefined();
    device.state.unread = null;
    await press(button('Try again', layer()!));
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
    expect(device.client.hide).not.toHaveBeenCalled();
  });

  it('keeps the list when the phone does not answer, and asks again by itself', async () => {
    const device = phone({refuse: new DeviceMapError('failed')});
    await mount(device.client);
    await open();
    expect(layer()?.querySelector('[role="alert"]')?.textContent).toContain('could not be shown');
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(4);
    // Not known to be missing: nothing is said of positions.
    expect(layer()?.textContent).not.toContain('No map position');
    device.state.refuse = undefined;
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 800)); });
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
  });

  it('opens again by itself once when the phone ended the map, and says so when it ends again', async () => {
    const {client, says} = phone();
    await mount(client);
    await open();
    await says(new DeviceMapError('gone'));
    await settle();
    expect(client.show).toHaveBeenCalledTimes(2);
    expect(client.show.mock.calls[1]![0]).not.toBe(client.show.mock.calls[0]![0]);
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
    await says(new DeviceMapError('gone'));
    await settle();
    expect(client.show).toHaveBeenCalledTimes(2);
    expect(layer()?.querySelector('[role="alert"]')).not.toBeNull();
    expect(layer()?.querySelector('.today-map__count')).toBeNull();
    await press(button('Try again', layer()!));
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
  });

  it('says nothing of the position of a record the phone has not read yet', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    await open();
    let finish: ((answer: MapAnswer) => void) | undefined;
    device.client.show.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    body = answer([row('n', 'New', 'planned', 8), row('a', 'Boiler', 'done', 9), row('b', 'Leak', 'planned', 10), row('d', 'Quote', 'dropped', 17, {address: {line1: 'Rua Nova 2'}})]);
    await device.changes();
    await settle();
    const text = (id: string) => layer()?.querySelector(`[data-stop="${id}"]`)?.textContent;
    expect(finish).toBeDefined();
    expect(text('n')).not.toContain('No map position');
    expect(text('d')).toContain('No map position');
    expect(layer()?.querySelector('.today-map__count')?.textContent).toBe('Loading the map');
    await press(layer()?.querySelector<HTMLElement>('[data-stop="b"]') ?? undefined);
    // By the record, whatever number its pin still has.
    expect(device.log[device.log.length - 1]).toBe('view 1 b');
    await press(button('Back to the list', layer()!));
    await act(async () => { finish?.({map: 1, change: 9, read: 1, unread: null, placed: ['a', 'b'], unplaced: ['n', 'd'], approximate: [], missing: {}, pictureMissing: false, tapped: null, position: null}); });
    await settle();
    expect(text('n')).toContain('No map position');
    expect(plain(layer()?.querySelector('.today-map__count')?.textContent)).toBe('2 of 4 stops on the map');
  });

  it('hears a record that comes after the last one left', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    await open();
    body = answer([]);
    device.state.placed = [];
    await device.changes();
    await settle();
    expect(layer()?.textContent).toContain('Nothing here right now.');
    expect(device.client.hide).not.toHaveBeenCalled();
    body = answer([row('n', 'New', 'planned', 11)]);
    device.state.placed = ['n'];
    await device.changes({placed: []});
    await settle();
    expect(layer()?.querySelector('[data-stop="n"]')?.textContent).toContain('New');
    expect(new Set(device.client.show.mock.calls.map(call => call[0])).size).toBe(1);
  });

  it('takes names and addresses off the screen when the lease runs out after a read that failed', async () => {
    const device = phone({unread: 'failed'});
    // As the device's own engine refuses a locked read (platform-device's tests/maps.rs reads the same refusal from it).
    let locked = false;
    const listed = {presentation: 'list', map: {object: stop, address: 'site', starts: 'starts', ends: 'ends', status: 'status'}, records: [row('b', 'Leak', 'planned', 10)]};
    const engine = createDashboardCardsApiClient('w', (async () => locked
      ? new Response(JSON.stringify({code: 'sync.lease_expired', status: 409}), {status: 409, headers: {'content-type': 'application/problem+json'}})
      : new Response(JSON.stringify(listed), {status: 200, headers: {'content-type': 'application/json'}})) as unknown as typeof fetch);
    await mount(device.client, () => engine.card(card.id, 'list'));
    await open();
    expect(layer()?.textContent).toContain('Leak');
    locked = true;
    await device.changes({unread: 'locked', placed: [], unplaced: []});
    await settle();
    expect(document.body.textContent).not.toMatch(/Leak|Rua/);
  });

  it('says so when the phone stops showing the member because the permission was taken away', async () => {
    const {client, says} = phone();
    await mount(client);
    await open();
    await press(button('Show where I am', layer()!));
    await says({position: 'denied'});
    expect(button('Show where I am', layer()!)).toBeDefined();
    expect(layer()?.textContent).toContain('Allow Location for it');
  });

  it('stops asking a phone that always refuses to hide', async () => {
    const {client} = phone();
    await mount(client);
    await open();
    client.hide.mockRejectedValue(new DeviceMapError('failed'));
    vi.useFakeTimers();
    try {
      act(() => root?.unmount());
      await vi.advanceTimersByTimeAsync(16_000);
      const calls = client.hide.mock.calls.length;
      expect(calls).toBeGreaterThan(4);
      await vi.advanceTimersByTimeAsync(120_000);
      expect(client.hide.mock.calls.length).toBeLessThanOrEqual(calls + 1);
    } finally {
      vi.useRealTimers();
    }
  });

  it('reads the card again when a record left the map, and draws what the card then lists', async () => {
    const device = phone();
    let body = day();
    const {cards} = await mount(device.client, () => body);
    await open();
    await device.says({tapped: 'b'});
    const reads = cards.card.mock.calls.length;
    body = answer([row('a', 'Boiler', 'done', 9), row('c', 'Tap', 'planned', 13)]);
    device.state.placed = ['a', 'c'];
    await device.changes({placed: ['a', 'c']});
    await settle();
    expect(cards.card.mock.calls.length).toBe(reads + 1);
    expect(device.client.show).toHaveBeenLastCalledWith(device.client.show.mock.calls[0]![0], stop, 'site', expect.arrayContaining([expect.objectContaining({record: 'c', look: 'next'})]), {approximate: 'approximate position', retry: false});
    // The chosen record is no longer there: its details are not either.
    expect(layer()?.textContent).not.toContain('Leak');
  });

  it('reads the card again when a record changed and its pin did not, once for each change', async () => {
    const device = phone();
    let body = day();
    const {cards} = await mount(device.client, () => body);
    await open();
    const reads = cards.card.mock.calls.length;
    const shows = device.client.show.mock.calls.length;
    body = answer([row('a', 'Boiler', 'done', 9), row('b', 'Leak', 'dropped', 10, {address: {line1: 'Rua Mudada 9', locality: 'Lisboa', country: 'PT', latitude: 38.8, longitude: -9.2}}), row('c', 'Tap', 'planned', 13)]);
    await device.changes();
    await settle();
    expect(cards.card.mock.calls.length).toBe(reads + 1);
    expect(layer()?.textContent).toContain('Rua Mudada 9');
    expect(device.client.show.mock.calls.length).toBe(shows + 1);
    expect(device.client.show.mock.calls[shows]![3].map(pin => pin.look)).toEqual(['finished', 'stopped', 'next']);
    await press(layer()?.querySelector<HTMLElement>('[data-stop="b"]') ?? undefined);
    expect(button('Directions', layer()!)?.getAttribute('href')).toContain('38.8,-9.2');
    // A tap and a missing picture say nothing of the records.
    await device.says({tapped: 'a'});
    await device.says({pictureMissing: true});
    await settle();
    expect(cards.card.mock.calls.length).toBe(reads + 1);
    expect(device.client.show.mock.calls.length).toBe(shows + 1);
  });

  it('reads the card again once the map is first drawn, for what changed since the card was read', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    body = answer([row('a', 'Boiler', 'done', 9), row('c', 'Tap', 'planned', 13)]);
    await open();
    await settle();
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(2);
    expect(layer()?.textContent).not.toContain('Leak');
  });

  it('says it is reading, locked or failed while it is not known which have a position', async () => {
    const device = phone();
    await mount(device.client);
    await open();
    await device.says({unread: 'loading', placed: []});
    expect(layer()?.querySelector('.today-map__slot')?.textContent).toContain('Loading the map');
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(4);
    expect(layer()?.textContent).not.toContain('No map position');
    expect(layer()?.querySelector('.today-map__count')).toBeNull();
    await device.says({unread: 'locked', placed: []});
    expect(layer()?.querySelector('[role="alert"]')?.textContent).toContain('locked until this phone syncs');
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(0);
    // Nothing says yet that it is unlocked.
    await device.says({unread: 'failed', placed: []});
    expect(layer()?.querySelector('[role="alert"]')).not.toBeNull();
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(0);
    // Read again after all: the map is still the same one.
    await device.says({});
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
    expect(device.client.hide).not.toHaveBeenCalled();
  });

  it('hides a map until the phone hears it, also after the page left', async () => {
    const {client, log} = phone();
    client.hide.mockRejectedValueOnce(new DeviceMapError('failed')).mockRejectedValueOnce(new DeviceMapError('failed'));
    await mount(client);
    await open();
    act(() => root?.unmount());
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 1200)); });
    expect(client.hide).toHaveBeenCalledTimes(3);
    expect(log[log.length - 1]).toBe('hide 1');
  });

  it('hides a map while the phone is still drawing other records on it', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    await open();
    device.client.show.mockImplementationOnce(() => new Promise(() => undefined));
    body = answer([row('a', 'Boiler', 'done', 9)]);
    await device.changes({placed: ['a']});
    await settle();
    await press(button('Today', layer()!));
    expect(device.log[device.log.length - 1]).toBe('hide 1');
  });

  /** The card as its own client answers it: a day, or a refusal with `status` and `code`. */
  function served() {
    const refusal: {now: [number, string] | null} = {now: null};
    const listed = {presentation: 'list', map: {object: stop, address: 'site', starts: 'starts', ends: 'ends', status: 'status'}, records: [row('b', 'Leak', 'planned', 10)]};
    const engine = createDashboardCardsApiClient('w', (async () => refusal.now
      ? new Response(JSON.stringify({code: refusal.now[1], status: refusal.now[0]}), {status: refusal.now[0], headers: {'content-type': 'application/problem+json'}})
      : new Response(JSON.stringify(listed), {status: 200, headers: {'content-type': 'application/json'}})) as unknown as typeof fetch);
    return {refusal, read: () => engine.card(card.id, 'list')};
  }
  const later = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });

  it('stays open while the card is read again after a passing failure, and gives up in the end', async () => {
    const device = phone();
    const {refusal, read} = served();
    const {cards} = await mount(device.client, read);
    await open();
    refusal.now = [503, 'storage.unavailable'];
    await device.changes();
    await settle();
    expect(layer()?.textContent).toContain('Leak');
    refusal.now = null;
    const before = cards.card.mock.calls.length;
    await later(1_200);
    expect(cards.card.mock.calls.length).toBe(before + 1);
    expect(layer()?.textContent).toContain('Leak');
    expect(device.client.hide).not.toHaveBeenCalled();
    refusal.now = [503, 'storage.unavailable'];
    vi.useFakeTimers();
    try {
      await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
      await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
      expect(layer()?.textContent).toContain('Leak');
      await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
      expect(layer()).toBeNull();
      const calls = cards.card.mock.calls.length;
      await act(async () => { await vi.advanceTimersByTimeAsync(120_000); });
      expect(cards.card.mock.calls.length).toBe(calls);
    } finally {
      vi.useRealTimers();
    }
  });

  it('shows no name while the phone\'s files are locked, and the same map once they are not', async () => {
    const device = phone();
    const {refusal, read} = served();
    Object.defineProperty(document, 'elementFromPoint', {configurable: true, value: () => document.querySelector('.today-map__slot')});
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 100, 390, 300));
    await mount(device.client, read);
    await open();
    expect(device.client.view.mock.calls.at(-1)![2].covered).toBe(false);
    refusal.now = [409, 'storage.workspace_locked'];
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
    await settle();
    expect(layer()).not.toBeNull();
    expect(document.body.textContent).not.toMatch(/Leak|Rua/);
    // The pins carry names too.
    expect(device.client.view.mock.calls.at(-1)![2].covered).toBe(true);
    await press(button('Try again', layer()!));
    expect(document.body.textContent).not.toMatch(/Leak|Rua/);
    refusal.now = null;
    await later(1_200);
    expect(layer()?.textContent).toContain('Leak');
    expect(device.client.view.mock.calls.at(-1)![2].covered).toBe(false);
    expect(device.client.hide).not.toHaveBeenCalled();
    Reflect.deleteProperty(document, 'elementFromPoint');
  });

  it.each([[401, 'auth.required'], [403, 'permission.denied'], [404, 'resource.unavailable'], [409, 'sync.lease_expired']])('closes at once when the card is refused with %i %s', async (status, code) => {
    const device = phone();
    const {refusal, read} = served();
    await mount(device.client, read);
    await open();
    refusal.now = [status, code];
    await device.changes();
    await settle();
    expect(layer()).toBeNull();
    expect(document.body.textContent).not.toMatch(/Leak|Rua/);
  });

  it('keeps the names hidden after Try again until the phone answers', async () => {
    const device = phone({unread: 'locked'});
    await mount(device.client);
    await open();
    device.client.show.mockImplementationOnce(() => new Promise(() => undefined));
    await press(button('Try again', layer()!));
    expect(layer()?.querySelector('.today-map__slot')?.textContent).toContain('Loading the map');
    expect(layer()?.textContent).not.toMatch(/Leak|Rua/);
  });

  it('does not open the details again of a record that left the list and came back', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    await open();
    await press(layer()?.querySelector<HTMLElement>('[data-stop="b"]') ?? undefined);
    body = answer([row('a', 'Boiler', 'done', 9)]);
    await device.changes();
    await settle();
    body = day();
    await device.changes();
    await settle();
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(4);
  });

  it('closes with the card when it is no longer the member\'s to see', async () => {
    const device = phone();
    let body: CardBody | DashboardCardsError = day();
    await mount(device.client, () => body);
    await open();
    body = new DashboardCardsError('missing');
    await device.changes({placed: []});
    await settle();
    expect(layer()).toBeNull();
    expect(device.log[device.log.length - 1]).toMatch(/^hide/);
  });

  it('draws nothing when the day empties, and says so', async () => {
    const device = phone();
    let body = day();
    await mount(device.client, () => body);
    await open();
    body = answer([]);
    await device.changes({placed: []});
    await settle();
    expect(layer()?.textContent).toContain('Nothing here right now.');
    expect(device.client.show.mock.calls.at(-1)![3]).toEqual([]);
  });

  it('gives way at once to a dialog that opens while records are drawn, and says so until the phone hears it', async () => {
    const device = phone();
    const {client} = device;
    let body = day();
    const covers: {by: Element | null} = {by: null};
    Object.defineProperty(document, 'elementFromPoint', {configurable: true, value: () => covers.by ?? document.querySelector('.today-map__slot')});
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 100, 390, 300));
    const dialog = document.createElement('div');
    try {
      await mount(client, () => body);
      await open();
      client.show.mockImplementationOnce(() => new Promise(() => undefined));
      body = answer([row('a', 'Boiler', 'done', 9)]);
      await device.changes({placed: ['a']});
      await settle();
      const before = client.view.mock.calls.length;
      client.view.mockRejectedValueOnce(new DeviceMapError('failed'));
      covers.by = dialog;
      await act(async () => { document.body.append(dialog); });
      await settle();
      expect(client.view.mock.calls.length).toBeGreaterThan(before);
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 700)); });
      const calls = client.view.mock.calls.slice(before);
      expect(calls.map(([, , view]) => view.covered)).toEqual([true, true]);
      expect(client.view.mock.calls[before]![1]).toBeGreaterThan(client.view.mock.calls[before - 1]![1]);
    } finally {
      dialog.remove();
      Reflect.deleteProperty(document, 'elementFromPoint');
    }
  });

  it('gives way to whatever covers it', async () => {
    const {client} = phone();
    const covers: {by: Element | null} = {by: null};
    Object.defineProperty(document, 'elementFromPoint', {configurable: true, value: () => covers.by ?? document.querySelector('.today-map__slot')});
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 100, 390, 300));
    try {
      await mount(client);
      await open();
      const views = () => client.view.mock.calls.map(([, , view]) => view);
      expect(views()[views().length - 1]).toEqual({frame: {x: 0, y: 100, width: 390, height: 300}, covered: false, selected: null});
      const dialog = document.createElement('div');
      covers.by = dialog;
      await act(async () => { document.body.append(dialog); });
      await settle();
      expect(views()[views().length - 1]?.covered).toBe(true);
      covers.by = null;
      await act(async () => { dialog.remove(); });
      await settle();
      expect(views()[views().length - 1]?.covered).toBe(false);
    } finally {
      Reflect.deleteProperty(document, 'elementFromPoint');
    }
  });
});

describe('how the records look', () => {
  const map = {object: stop, address: 'site', starts: 'starts', status: 'status'};
  const shown = (id: string, status: unknown): ShownRecord => ({id, name: id, route: null, fields: [], map: {starts: null, ends: null, status}});

  it('says nothing is next or finished when the field cannot be read', () => {
    expect(stopsOf([shown('a', 'done'), shown('b', 'planned')], map, null).map(item => [item.look, item.status])).toEqual([['other', ''], ['other', '']]);
    expect(stopsOf([shown('a', 'unheard'), shown('b', 'planned')], map, description).map(item => item.look)).toEqual(['other', 'next']);
  });

  it('writes an object\'s name inside a sentence', () => {
    expect([insideSentence('Visits'), insideSentence('SLAs'), insideSentence('')]).toEqual(['visits', 'SLAs', '']);
  });
});

describe('addresses without coordinates', () => {
  it('are spoken of in Portuguese with the glossary’s words: ativar, never ligar', () => {
    const texts = Object.entries(portuguese).filter(([id]) => id.startsWith('today.map.lookup_'));
    expect(texts.length).toBeGreaterThan(3);
    expect(texts.filter(([, text]) => /\b(des)?lig(a|á|ue)(?!ç)/i.test(text))).toEqual([]);
  });

  const rowText = (id: string) => plain(layer()?.querySelector(`[data-stop="${id}"]`)?.textContent);
  const none = (missing: Record<string, MapMissing>) => {
    const device = phone({placed: []});
    Object.assign(device.state, {unplaced: ['a', 'b', 'c', 'd'], missing});
    return device;
  };

  it('are listed while they are looked up, and drawn when found', async () => {
    const {client, state, says} = none({a: 'looking', b: 'looking', c: 'looking', d: 'looking'});
    await mount(client);
    await open();
    expect(rowText('b')).toContain('Leak');
    expect(rowText('b')).toContain('Looking up this address…');
    expect(layer()?.querySelector('.today-map__slot [role="status"]')?.textContent).toBe('Looking up the addresses. They are in the list meanwhile.');
    Object.assign(state, {placed: ['a', 'b'], unplaced: ['c', 'd'], approximate: ['b'], missing: {c: 'not_found'}});
    await says({});
    expect(rowText('a')).not.toContain('approximate');
    expect(rowText('b')).toContain('Rua Leak 1 \u00b7 approximate position');
    expect(rowText('c')).toContain('This address was not found on the map');
    expect(rowText('d')).toContain('No map position for this address');
    // The phone says so of the pin too, in the page's words.
    expect(client.show.mock.calls[0]![4]).toEqual({approximate: 'approximate position', retry: false});
    await press(layer()?.querySelector<HTMLElement>('[data-stop="b"]') ?? undefined);
    expect(layer()?.querySelector('.today-map__details .today-map__where')?.textContent).toBe('Approximate position');
  });

  it('are tried again when the member asks and when the phone is back online', async () => {
    const {client} = none({a: 'waiting', b: 'waiting'});
    online.mockReturnValue(false);
    await mount(client);
    await open();
    expect(rowText('a')).toContain('Map position not looked up yet');
    expect(layer()?.textContent).toContain('They are tried again when there is a connection.');
    expect(button('Try again', layer()!)).toBeUndefined();
    expect(client.show).toHaveBeenCalledTimes(1);
    online.mockReturnValue(true);
    await act(async () => { window.dispatchEvent(new Event('online')); });
    await settle();
    expect(client.show).toHaveBeenCalledTimes(2);
    expect(client.show.mock.calls[1]![4].retry).toBe(true);
    await press(button('Try again', layer()!));
    expect(client.show).toHaveBeenCalledTimes(3);
    expect(client.show.mock.calls[2]![4].retry).toBe(true);
  });

  it('are not tried again by the page while the phone stays online', async () => {
    const {client, state, says} = none({a: 'looking'});
    await mount(client);
    await open();
    Object.assign(state, {missing: {a: 'waiting'}});
    await says({});
    await settle();
    expect(rowText('a')).toContain('Map position not looked up yet');
    expect(client.show).toHaveBeenCalledTimes(1);
  });

  it('are tried again once each time the phone comes back online, and by no other request', async () => {
    const {client, state, says} = none({a: 'waiting'});
    let status = 'planned';
    await mount(client, () => answer([row('a', 'Boiler', status, 9)]));
    await open();
    const goes = async (up: boolean) => {
      online.mockReturnValue(up);
      await act(async () => { window.dispatchEvent(new Event(up ? 'online' : 'offline')); });
      await settle();
    };
    const retries = () => client.show.mock.calls.map(call => call[4].retry);
    await goes(false);
    await goes(true);
    expect(retries()).toEqual([false, true]);
    // Still waiting: one try for one return.
    Object.assign(state, {missing: {a: 'looking'}});
    await says({});
    Object.assign(state, {missing: {a: 'waiting'}});
    await says({});
    await settle();
    expect(retries()).toEqual([false, true]);
    // The records changed: they are drawn again, and nothing is retried.
    status = 'done';
    state.read += 1;
    await says({});
    await settle();
    expect(retries()).toEqual([false, true, false]);
    await goes(false);
    await goes(true);
    expect(retries()).toEqual([false, true, false, true]);
  });

  it('keep the focus in the map when the button that was pressed goes', async () => {
    const {client, state, says} = none({a: 'waiting'});
    await mount(client);
    await open();
    const again = button('Try again', layer()!);
    again?.focus();
    expect(document.activeElement).toBe(again);
    Object.assign(state, {missing: {a: 'looking'}});
    await press(again);
    await says({});
    expect(button('Try again', layer()!)).toBeUndefined();
    expect(document.activeElement).toBe(layer());
  });

  it.each(['off', 'undecided'] as const)('say that lookup is %s, what it sends, and turn it on', async why => {
    const {client, state} = none({a: why, b: why});
    const turnOn = vi.fn(async () => undefined).mockRejectedValueOnce(new Error('no'));
    await mount(client, day, turnOn);
    await open();
    // Everything a yes covers, before it is given: these addresses, later
    // ones, and that the arrival prompt sends them without the map.
    const said = plain(layer()?.querySelector('.today-map__lookup')?.textContent);
    expect(said).toContain('the phone sends the saved addresses on the schedule, today’s and later ones, to Apple');
    expect(said).toContain('even when this map is not opened, to ask when someone arrives');
    expect(said).toContain('The address box sends what is typed and tapped in it, and may send a country');
    const turn = button('Turn on map positions', layer()!);
    turn?.focus();
    await press(turn);
    expect(layer()?.querySelector('[role="alert"]')?.textContent).toBe('The setting could not be saved. Try again in a moment.');
    expect(client.show).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(button('Turn on map positions', layer()!));
    Object.assign(state, {missing: {a: 'looking', b: 'looking'}});
    await press(button('Turn on map positions', layer()!));
    expect(turnOn).toHaveBeenCalledTimes(2);
    expect(client.show).toHaveBeenCalledTimes(2);
    expect(button('Turn on map positions', layer()!)).toBeUndefined();
    expect(document.activeElement).toBe(layer());
  });

  it('say who can turn lookup on to a member who may not', async () => {
    const {client, state} = phone({placed: ['a']});
    Object.assign(state, {unplaced: ['b', 'c', 'd'], missing: {b: 'off'}});
    await mount(client);
    await open();
    expect(layer()?.querySelector('.today-map__sheet')?.textContent).toContain('Someone who manages its map settings can turn them on in a browser');
    expect(button('Turn on map positions', layer()!)).toBeUndefined();
  });
});
