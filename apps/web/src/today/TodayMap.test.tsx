// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapPin, type MapPosition, type MapView} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {LanguageProvider} from '../i18n';
import type {ObjectDescription, ObjectField} from '../objects/api';
import type {AppCardContribution} from '../shell/types';
import {cardBodyFromApi, DashboardCardsError, type CardBody, type DashboardCardsClient} from './api';
import {TodayCards} from './TodayCards';
import {insideSentence, stopsOf} from './TodayMap';
import type {ShownRecord} from './format';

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
function phone(options: {available?: boolean; placed?: string[]; position?: MapPosition; refuse?: DeviceMapError} = {}) {
  let wake: ((answer: MapAnswer | Error) => void) | undefined;
  const log: string[] = [];
  const state = {placed: options.placed ?? ['a', 'b', 'c'], refuse: options.refuse, next: 1, change: 1};
  const base = (map: number): MapAnswer => ({map, change: state.change, placed: state.placed, pictureMissing: false, tapped: null});
  const client = {
    available: vi.fn(async () => options.available ?? true),
    show: vi.fn(async (_object: string, _address: string, pins: readonly MapPin[], map?: number) => {
      log.push(`show ${pins.map(pin => pin.record).join('')}`);
      if (state.refuse) throw state.refuse;
      return base(map ?? state.next++);
    }),
    view: vi.fn(async (map: number, view: MapView) => { log.push(`view ${map} ${view.selected}`); }),
    next: vi.fn((_map: number, _after: number, signal?: AbortSignal) => new Promise<MapAnswer | null>((resolve, reject) => {
      wake = value => value instanceof Error ? reject(value) : resolve(value);
      signal?.addEventListener('abort', () => reject(new Error('aborted')));
    })),
    position: vi.fn(async (_map: number, shown: boolean): Promise<MapPosition> => shown ? options.position ?? 'shown' : 'off'),
    hide: vi.fn(async (map: number) => { log.push(`hide ${map}`); }),
  } satisfies DeviceMapClient;
  const says = async (change: Partial<MapAnswer> | Error) => act(async () => {
    state.change += 1;
    wake?.(change instanceof Error ? change : {...base(1), ...change});
    await new Promise(resolve => setTimeout(resolve, 5));
  });
  return {client, log, state, says};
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
async function mount(map: DeviceMapClient | null, read: () => CardBody | DashboardCardsError = day) {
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
    root?.render(<LanguageProvider><DeviceMapContext.Provider value={map}>
      <TodayCards cards={list} client={cards} describe={describe} userName={nobody} onNavigate={onNavigate} />
    </DeviceMapContext.Provider></LanguageProvider>);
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
    const [object, address, pins] = client.show.mock.calls[0]!;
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
    expect(log[log.length - 1]).toBe('view 1 2');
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
    expect(log).toEqual([]);
    await act(async () => { finish?.({map: 9, change: 1, placed: ['a'], pictureMissing: false, tapped: null}); });
    await settle();
    expect(log).toEqual(['hide 9']);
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

  it('keeps the list when the map is refused, says why, and tries again', async () => {
    const device = phone({refuse: new DeviceMapError('locked')});
    await mount(device.client);
    await open();
    expect(layer()?.querySelector('[role="alert"]')?.textContent).toContain('locked until this phone syncs');
    expect(layer()?.querySelectorAll('[data-stop]')).toHaveLength(4);
    // Not known to be missing: nothing is said of positions.
    expect(layer()?.textContent).not.toContain('No map position');
    expect(button('Show where I am', layer()!)).toBeUndefined();
    device.state.refuse = undefined;
    await press(button('Try again', layer()!));
    expect(layer()?.querySelector('.today-map__count')).not.toBeNull();
  });

  it('shows nothing as on the map once the phone says the map is gone', async () => {
    const {client, says} = phone();
    await mount(client);
    await open();
    await says(new DeviceMapError('gone'));
    expect(layer()?.querySelector('[role="alert"]')).not.toBeNull();
    expect(layer()?.querySelector('.today-map__count')).toBeNull();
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
    await device.says({placed: ['a', 'c']});
    await settle();
    expect(cards.card.mock.calls.length).toBe(reads + 1);
    expect(device.client.show).toHaveBeenLastCalledWith(stop, 'site', expect.arrayContaining([expect.objectContaining({record: 'c', look: 'next'})]), 1);
    // The chosen record is no longer there: its details are not either.
    expect(layer()?.textContent).not.toContain('Leak');
  });

  it('closes with the card when it is no longer the member\'s to see', async () => {
    const device = phone();
    let body: CardBody | DashboardCardsError = day();
    await mount(device.client, () => body);
    await open();
    body = new DashboardCardsError('missing');
    await device.says({placed: []});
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
    await device.says({placed: []});
    await settle();
    expect(layer()?.textContent).toContain('Nothing here right now.');
    expect(device.log[device.log.length - 1]).toBe('hide 1');
  });

  it('gives way to whatever covers it', async () => {
    const {client} = phone();
    const covers: {by: Element | null} = {by: null};
    Object.defineProperty(document, 'elementFromPoint', {configurable: true, value: () => covers.by ?? document.querySelector('.today-map__slot')});
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 100, 390, 300));
    try {
      await mount(client);
      await open();
      const views = () => client.view.mock.calls.map(([, view]) => view);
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
