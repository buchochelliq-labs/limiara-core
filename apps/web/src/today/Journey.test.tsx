// @vitest-environment happy-dom
import {readFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapMissing, type MapRoute, type MapUnread, type MapWays} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {createDeviceSessionClient} from '../device/session';
import {NavigationContext, readNavigationApp, type NavigationApp, type NavigationClient, type NavigationTarget} from '../device/navigation';
import {LanguageProvider} from '../i18n';
import {DirectionsProvider} from '../objects/Directions';
import {messageHost} from '../objects/messageLink';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {createAddressLookupClient} from '../workspace/addressLookup';
import type {AppCardContribution} from '../shell/types';
import {cardBodyFromApi, DashboardCardsError, type CardBody, type DashboardCardsClient} from './api';
import {arrivalStartedEvent} from '../device/arrival';
import {TodayCards} from './TodayCards';
import {arrives, forgetWays, setOff, wayTo, waysOf} from './ways';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const stop = 'acme.rounds:stop';
const card: AppCardContribution = {id: 'acme.rounds:next', plugin: 'acme.rounds', label: 'Next stop', presentation: 'next', route: null};
const place = {label: 'Ana Silva', line1: 'Av. da Liberdade 210', locality: 'Lisboa', country: 'PT'};
const start = {name: 'start', label: 'Start', fields: []};
const undo = {name: 'not_going', label: 'Not going', fields: [], confirm: true};
type Options = {address?: unknown; /** What the journey leads to, when not that. */ to?: unknown; undo?: unknown; version?: number};
const body = (status: 'planned' | 'travelling' | 'started', {address = place, to = address, undo: back = undo, version = 3}: Options = {}): CardBody => cardBodyFromApi({
  presentation: 'next',
  record: {id: 'a', name: 'Leak under the sink', route: `/o/${stop}/a`, version, fields: [], address},
  actions: status === 'planned' ? [{name: 'go', label: 'Set off', fields: [], message: true}, start] : status === 'travelling' ? [start] : [],
  ...(status === 'travelling' ? {journey: {object: stop, action: 'go', address: 'site', to, message: true, ...(back ? {undo: back} : {})}} : {}),
}, 'next');

/** The phone: its map, its directions apps, and what it was asked. */
function phone(options: {available?: boolean; missing?: MapMissing | 'none'; approximate?: boolean; route?: () => Promise<MapRoute>; apps?: NavigationApp[]} = {}) {
  let maps = 0;
  let change = 1;
  const said: {next?: {resolve: (answer: MapAnswer) => void; reject: (why: Error) => void}} = {};
  const state = {missing: options.missing, answer: options.route ?? (async (): Promise<MapRoute> => { held = Date.now() + 840_000; return {outcome: 'found', seconds: 840, metres: 5230, arrivesAt: held}; })};
  const base = (map: number): MapAnswer => ({map, change: 1, read: 0, unread: null, placed: state.missing ? [] : ['a'], unplaced: state.missing ? ['a'] : [], approximate: options.approximate ? ['a'] : [], missing: state.missing && state.missing !== 'none' ? {a: state.missing} : {}, pictureMissing: false, tapped: null, position: null});
  const map = {
    available: vi.fn(async (): Promise<boolean | null> => options.available ?? true),
    ways: vi.fn(async (): Promise<MapWays | null> => (options.available === false ? null : {allowed: yes, company: 'Mapmakers'})),
    allowWays: vi.fn(async (allowed: boolean) => { yes = allowed; }),
    show: vi.fn(async () => base(maps = Math.max(maps, 1))),
    view: vi.fn(async () => undefined),
    next: vi.fn((_map: number, _after: number, signal?: AbortSignal) => new Promise<MapAnswer | null>((resolve, reject) => { said.next = {resolve, reject}; signal?.addEventListener('abort', () => reject(new Error('aborted'))); })),
    position: vi.fn(async () => 'off' as const),
    route: vi.fn(async (_map: number, _record: string) => state.answer()),
    arrival: vi.fn(async (_record: string): Promise<number | null> => held),
    hide: vi.fn(async () => undefined),
  } satisfies DeviceMapClient;
  const navigation = {
    apps: vi.fn(async (): Promise<NavigationApp[]> => options.apps ?? [{id: 'apple', name: 'Apple Maps'}, {id: 'google', name: 'Google Maps'}, {id: 'waze', name: 'Waze'}]),
    open: vi.fn(async (_app: string, _to: NavigationTarget) => true),
  } satisfies NavigationClient;
  return {
    map, navigation, state,
    /** The phone tells the page that it knows, or no longer knows, what is on the map. */
    tell: async (unread: MapUnread | null) => { await act(async () => { said.next?.resolve({...base(maps), change: change += 1, unread, ...(unread ? {placed: []} : {})}); }); await settle(); },
    /** The phone could not load the picture of the map, or has it again. */
    picture: async (pictureMissing: boolean) => { await act(async () => { said.next?.resolve({...base(maps), change: change += 1, pictureMissing}); }); await settle(); },
    /** The phone ended the map, and gives the next one another number. */
    end: async () => { maps += 1; await act(async () => { said.next?.reject(new DeviceMapError('gone')); }); await settle(); },
  };
}

let root: Root | undefined;
let container: HTMLDivElement | undefined;
let online: ReturnType<typeof vi.spyOn>;
let visibility: DocumentVisibilityState = 'visible';
/** The yes the shell keeps, for whoever is asked. */
let yes = false;
/** When the member arrives, as the shell holds it. */
let held: number | null = null;
beforeEach(() => {
  visibility = 'visible';
  yes = false;
  held = null;
  online = vi.spyOn(window.navigator, 'onLine', 'get').mockReturnValue(true);
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility);
  vi.spyOn(messageHost, 'onPhone').mockResolvedValue(true);
  vi.spyOn(messageHost, 'open').mockResolvedValue('opened');
});
afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  window.localStorage.clear();
  forgetWays();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const settle = (ms = 30) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
async function mount(device: ReturnType<typeof phone> | null, first: CardBody | (() => CardBody), after: Record<string, CardBody> = {}, turnOn?: () => Promise<void>) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  let now = first;
  const cards = {
    card: vi.fn(async () => (typeof now === 'function' ? now() : now)),
    runAction: vi.fn(async (_object: string, _record: string, action: string) => { now = after[action] ?? now; }),
    prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678', body: 'On my way'})),
  } satisfies DashboardCardsClient;
  const list = [card];
  const scope = {workspaceId: 'w', memberId: 'm', appId: 'app'} as unknown as Parameters<typeof TodayCards>[0]['layoutScope'];
  const layouts = {load: async () => ({layout: undefined, revision: 0}), save: async () => ({revision: 0})} as unknown as Parameters<typeof TodayCards>[0]['layouts'];
  await act(async () => {
    root?.render(<LanguageProvider><AddressLookupContext.Provider value={{client: createAddressLookupClient(), turnOn}}><DeviceMapContext.Provider value={device?.map ?? null}><NavigationContext.Provider value={device?.navigation ?? null}><DirectionsProvider>
      <TodayCards cards={list} client={cards} layoutScope={scope} layouts={layouts} describe={nothing} userName={nobody} onNavigate={() => undefined} />
    </DirectionsProvider></NavigationContext.Provider></DeviceMapContext.Provider></AddressLookupContext.Provider></LanguageProvider>);
  });
  await settle();
  return {cards, answers: (next: CardBody | (() => CardBody)) => { now = next; }};
}
const nothing = async () => { throw new Error('not described'); };
const nobody = async () => undefined;
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2066-\u2069]/g, '').replace(/\u00a0|\u202f/g, ' ');
const button = (name: string, within: ParentNode = document) => Array.from(within.querySelectorAll<HTMLElement>('button, a')).find(item => plain(item.getAttribute('aria-label') ?? item.textContent) === name);
const press = async (name: string, within: ParentNode = document) => { const found = button(name, within); expect(found, name).toBeDefined(); await act(async () => { found?.click(); }); await settle(); };
const screen = () => document.querySelector<HTMLElement>('.today-way');
const text = () => plain(screen()?.textContent);
const show = async (state: DocumentVisibilityState) => { visibility = state; await act(async () => { document.dispatchEvent(new Event('visibilitychange')); }); await settle(); };
/** The member has said yes on this phone before. */
const agreed = () => { yes = true; };

describe('the way to the next record', () => {
  it('opens after the action and its message, and asks for one route once the member is back', async () => {
    agreed();
    const device = phone();
    await mount(device, body('planned'), {go: body('travelling', {version: 4})});
    expect(button('Show the route')).toBeUndefined();
    await press('Set off');
    expect(messageHost.open).toHaveBeenCalledTimes(1);
    expect(screen()).not.toBeNull();
    expect(device.map.route).not.toHaveBeenCalled();
    await show('hidden');
    expect(device.map.route).not.toHaveBeenCalled();
    await show('visible');
    expect(device.map.route).toHaveBeenCalledTimes(1);
    expect(device.map.route).toHaveBeenCalledWith(1, 'a');
    expect(text()).toMatch(/About \d\d:\d\d/);
    expect(text()).toContain('14 min');
    expect(text()).toContain('5.2 km by car');
    expect(document.activeElement).toBe(screen()?.querySelector('h2'));
    await show('hidden');
    await show('visible');
    expect(device.map.route).toHaveBeenCalledTimes(1);
  });

  it('says what the phone sends before the first route, and asks for nothing until the member agrees', async () => {
    const device = phone();
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toContain('this phone sends where it is and this address to Mapmakers');
    expect(device.map.route).not.toHaveBeenCalled();
    await press('Show the route', screen() ?? document);
    // The shell keeps the yes, for this member and workspace: the page keeps none.
    expect(device.map.allowWays).toHaveBeenCalledWith(true);
    expect(window.localStorage.length).toBe(0);
    expect(device.map.route).toHaveBeenCalledTimes(1);
    await press('Back');
    expect(screen()).toBeNull();
    expect(document.activeElement).toBe(button('Show the route'));
    await press('Show the route');
    expect(device.map.route).toHaveBeenCalledTimes(2);
  });

  it('asks for nothing on a yes that was not kept, and asks again when it was taken back', async () => {
    const device = phone();
    device.map.allowWays.mockRejectedValueOnce(new DeviceMapError('failed'));
    await mount(device, body('travelling'));
    await press('Show the route');
    await press('Show the route', screen() ?? document);
    expect(device.map.route).not.toHaveBeenCalled();
    expect(text()).toContain('could not keep your choice');
    await press('Show the route', screen() ?? document);
    expect(device.map.route).toHaveBeenCalledTimes(1);
    await press('Back');
    // Taken back on another page of the app, since this one read it.
    device.state.answer = async () => ({outcome: 'not_allowed'});
    await press('Show the route');
    expect(text()).toContain('this phone sends where it is and this address to Mapmakers');
    expect(device.map.route).toHaveBeenCalledTimes(2);
  });

  it('leads to the address the journey names, not to another one of the record', async () => {
    agreed();
    const device = phone();
    await mount(device, body('travelling', {address: {line1: 'Billing 1', locality: 'Porto', country: 'PT'}, to: place}));
    await press('Show the route');
    expect(text()).toContain('Av. da Liberdade 210');
    expect(text()).not.toContain('Billing');
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    await press('Start navigation');
    expect(device.navigation.open).toHaveBeenCalledWith('waze', {address: 'Av. da Liberdade 210, Lisboa, PT'});
    await press('Back');
  });

  it('says that an arrival is from before when the route cannot be shown now', async () => {
    agreed();
    const device = phone();
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toMatch(/About \d/);
    await press('Back');
    online.mockReturnValue(false);
    await press('Show the route');
    expect(text()).not.toContain('no route or arrival time');
    expect(text()).toContain('The arrival time is from when you last asked');
    expect(text()).toMatch(/About \d/);
    await press('Back');
    // Any other reason leaves no arrival beside it.
    online.mockReturnValue(true);
    device.state.answer = async () => ({outcome: 'denied'});
    await press('Show the route');
    expect(text()).toContain('may not use the phone\u2019s position');
    expect(text()).not.toMatch(/About \d/);
    await press('Back');
    // Nor beside the question, nor while the next one is worked out.
    device.state.answer = async () => ({outcome: 'not_allowed'});
    await press('Show the route');
    expect(text()).toContain('this phone sends where it is and this address to Mapmakers');
    expect(text()).not.toMatch(/About \d/);
    device.state.answer = () => new Promise<MapRoute>(() => undefined);
    await press('Show the route', screen() ?? document);
    expect(text()).toContain('Working out the route');
    expect(text()).not.toMatch(/About \d/);
    await press('Back');
    // Without a signal it is there, and is said to be from before.
    online.mockReturnValue(false);
    await press('Show the route');
    expect(text()).toContain('The arrival time is from when you last asked');
    expect(text()).toMatch(/About \d/);
  });

  it('shows no arrival over a map that failed, and says when its picture is missing', async () => {
    agreed();
    const device = phone();
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toMatch(/About \d/);
    await device.picture(true);
    expect(text()).toContain('The map picture could not be loaded');
    expect(text()).toMatch(/About \d/);
    await device.picture(false);
    expect(text()).not.toContain('The map picture could not be loaded');
    await device.tell('not_available');
    expect(text()).not.toMatch(/About \d/);
    expect(text()).not.toContain('5.2 km');
    // The same for one from before.
    await press('Back');
    await press('Show the route');
    await device.tell('not_available');
    expect(text()).not.toMatch(/About \d/);
  });

  it('offers the route again whenever the one it found is not shown any more', async () => {
    agreed();
    const device = phone({route: async () => ({outcome: 'found', seconds: 60, metres: 800, arrivesAt: Date.now() + 60_000})});
    await mount(device, body('travelling'));
    await press('Show the route');
    const again = () => button('Show the route', screen() ?? document);
    expect(again()).toBeUndefined();
    // The phone read its records again and drew the map without the line.
    await device.tell('loading');
    await device.tell(null);
    expect(again()).toBeDefined();
    await press('Show the route', screen() ?? document);
    expect(device.map.route).toHaveBeenCalledTimes(2);
    expect(again()).toBeUndefined();
    // The map was opened again, as another one.
    await device.end();
    await press('Show the route', screen() ?? document);
    expect(device.map.route).toHaveBeenLastCalledWith(2, 'a');
    // The arrival has passed.
    const real = Date.now();
    vi.spyOn(Date, 'now').mockReturnValue(real + 61_000);
    await show('visible');
    expect(text()).not.toMatch(/About \d/);
    await press('Show the route', screen() ?? document);
    expect(device.map.route).toHaveBeenCalledTimes(4);
  });

  it('says since when the member is on the way while there is no arrival', async () => {
    const device = phone();
    await mount(device, body('planned'), {go: body('travelling', {version: 4})});
    await press('Set off');
    expect(text()).toMatch(/On the way since \d\d:\d\d/);
  });

  it('asks for no route while the app is behind, message or not', async () => {
    agreed();
    const device = phone();
    await mount(device, body('travelling'));
    visibility = 'hidden';
    await press('Show the route');
    expect(device.map.route).not.toHaveBeenCalled();
    await show('visible');
    expect(device.map.route).toHaveBeenCalledTimes(1);
  });

  it('leaves the focus where the member had it when they come back to the app', async () => {
    agreed();
    await mount(phone(), body('travelling'));
    await press('Show the route');
    const start = button('Start', screen() ?? document);
    start?.focus();
    await show('hidden');
    await show('visible');
    expect(document.activeElement).toBe(start);
  });

  it('closes when the phone locks, and does not open again by itself', async () => {
    agreed();
    const {answers} = await mount(phone(), body('travelling'));
    await press('Show the route');
    answers(() => { throw new DashboardCardsError('locked'); });
    await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); });
    await settle();
    expect(screen()).toBeNull();
    answers(body('travelling'));
    await show('visible');
    expect(button('Show the route')).toBeDefined();
    expect(screen()).toBeNull();
  });

  it('forgets the way once it is over', async () => {
    agreed();
    const {answers} = await mount(phone(), body('travelling'));
    await press('Show the route');
    await press('Back');
    expect(waysOf('w', 'm').size).toBe(1);
    answers(body('planned'));
    await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); });
    await settle();
    expect(waysOf('w', 'm').size).toBe(0);
  });

  it('takes one press at a time', async () => {
    agreed();
    const {cards} = await mount(phone(), body('travelling', {version: 4}));
    cards.runAction.mockImplementation(() => new Promise<void>(() => undefined));
    await press('Show the route');
    await press('Start', screen() ?? document);
    await press('Start', screen() ?? document);
    await press('Not going');
    await press('Send message again');
    expect(cards.runAction).toHaveBeenCalledTimes(1);
    expect(document.querySelector('.ui-modal')).toBeNull();
    expect(cards.prepareMessage).not.toHaveBeenCalled();
  });

  it('stays on the card where the shell has no map and opens neither directions nor messages, as on Android and a desktop', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(false);
    const device = phone({available: false, apps: []});
    const {cards} = await mount(device, body('planned'), {go: body('travelling', {version: 4})});
    await press('Set off');
    await settle();
    expect(cards.runAction).toHaveBeenCalledTimes(1);
    expect(screen()).toBeNull();
    for (const name of ['On the way', 'Show the route']) expect(button(name)).toBeUndefined();
    expect(button('Start')).toBeDefined();
    // Once the shell opens messages the way is offered, and still does not open by itself.
    vi.mocked(messageHost.onPhone).mockResolvedValue(true);
    await show('hidden');
    await show('visible');
    expect(button('On the way')).toBeDefined();
    expect(screen()).toBeNull();
  });

  it.each([
    ['directions only', [{id: 'pathfinder', name: 'Pathfinder'}], false, ['Start navigation'], ['Send message again']],
    ['messages only', [], true, ['Send message again'], ['Start navigation']],
  ] as [string, NavigationApp[], boolean, string[], string[]][])('opens without a map with the controls that work: %s', async (_name, apps, texts, there, not) => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(texts);
    await mount(phone({available: false, apps}), body('travelling'));
    await press('On the way');
    for (const name of [...there, 'Start', 'Not going']) expect(button(name, screen() ?? undefined), name).toBeDefined();
    for (const name of not) expect(button(name, screen() ?? undefined), name).toBeUndefined();
  });

  it('shows only the controls that work beside a map too', async () => {
    vi.spyOn(messageHost, 'onPhone').mockResolvedValue(false);
    await mount(phone({apps: []}), body('travelling'));
    await press('Show the route');
    expect(screen()?.querySelector('.today-map__slot')).not.toBeNull();
    for (const name of ['Send message again', 'Start navigation']) expect(button(name, screen() ?? undefined), name).toBeUndefined();
  });

  it('reads the card again without a map, when the screen opens and when the app is back in front', async () => {
    const {cards, answers} = await mount(phone({available: false}), body('travelling'));
    answers(body('travelling', {address: {...place, line1: 'Rua Nova 1'}}));
    expect(cards.card).toHaveBeenCalledTimes(1);
    await press('On the way');
    expect(cards.card).toHaveBeenCalledTimes(2);
    expect(text()).toContain('Rua Nova 1');
    answers(body('travelling', {address: {...place, line1: 'Rua Velha 2'}}));
    await show('hidden');
    await show('visible');
    expect(cards.card).toHaveBeenCalledTimes(3);
    expect(text()).toContain('Rua Velha 2');
    expect(text()).not.toContain('Rua Nova 1');
  });

  it('does not take a map that did not answer for none, and asks again', async () => {
    const device = phone();
    device.map.available.mockResolvedValueOnce(null);
    await mount(device, body('travelling'));
    expect(button('On the way')).toBeUndefined();
    await settle(700);
    expect(button('Show the route')).toBeDefined();
    act(() => root?.unmount());
    container?.remove();
    // Silent for longer: what works is offered, and the app back in front asks again.
    const silent = phone();
    silent.map.available.mockResolvedValue(null);
    await mount(silent, body('travelling'));
    await settle(3_000);
    expect(button('On the way')).toBeDefined();
    silent.map.available.mockResolvedValue(true);
    await show('hidden');
    await show('visible');
    expect(button('Show the route')).toBeDefined();
  });

  it('says that the yes could not be read, and reads it again', async () => {
    const device = phone();
    agreed();
    device.map.ways.mockRejectedValueOnce(new DeviceMapError('failed'));
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toContain('The route could not be worked out');
    expect(device.map.route).not.toHaveBeenCalled();
    await press('Try again');
    expect(device.map.route).toHaveBeenCalledTimes(1);
    expect(text()).not.toContain('could not be worked out');
  });

  it('opens on an iPhone without a map, with the message, navigation and the next step', async () => {
    agreed();
    const device = phone({available: false});
    const {cards} = await mount(device, body('planned'), {go: body('travelling', {version: 4}), start: body('started', {version: 5})});
    await press('Set off');
    expect(messageHost.open).toHaveBeenCalledTimes(1);
    await show('hidden');
    await show('visible');
    expect(text()).toContain('Av. da Liberdade 210');
    expect(text()).toContain('On the way since');
    // No map, no question, and nothing said to be wrong, with a signal or without.
    for (const signal of [true, false]) {
      online.mockReturnValue(signal);
      await act(async () => { window.dispatchEvent(new Event(signal ? 'online' : 'offline')); });
      expect(screen()?.querySelector('.today-map__slot, [role="alert"], .today-map__notice, .today-map__lookup')).toBeNull();
    }
    for (const asked of [device.map.show, device.map.route, device.map.allowWays]) expect(asked).not.toHaveBeenCalled();
    await press('Start navigation');
    await press('Open Apple Maps');
    expect(device.navigation.open).toHaveBeenCalledWith('apple', {address: 'Av. da Liberdade 210, Lisboa, PT'});
    await press('Send message again');
    expect(messageHost.open).toHaveBeenCalledTimes(2);
    await press('Back');
    await press('On the way');
    expect(screen()).not.toBeNull();
    await press('Start', screen() ?? document);
    expect(cards.runAction).toHaveBeenLastCalledWith(stop, 'a', 'start', 4, {});
    expect(screen()).toBeNull();
  });

  it('is not offered in a browser', async () => {
    await mount(null, body('planned'), {go: body('travelling')});
    await press('Set off');
    expect(screen()).toBeNull();
  });

  it('says why there is no route, and navigation still works from the address', async () => {
    agreed();
    const cases: [MapRoute['outcome'], string][] = [
      ['denied', 'may not use the phone\u2019s position'], ['off', 'Check that Location Services are on'], ['imprecise', 'Allow Precise Location'],
      ['not_found', 'No route by car'], ['failed', 'could not be worked out'], ['no_pin', 'has no position on the map'], ['too_many', 'asked for many routes'], ['lookup_off', 'Map positions are not turned on'],
    ];
    const device = phone();
    await mount(device, body('travelling'));
    for (const [outcome, said] of cases) {
      device.state.answer = async () => ({outcome}) as MapRoute;
      await press('Show the route');
      expect(text(), outcome).toContain(said);
      expect(text(), outcome).not.toMatch(/About \d/);
      expect(button('Start navigation', screen() ?? document), outcome).toBeDefined();
      await press('Back');
    }
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    await press('Show the route');
    await press('Start navigation');
    expect(device.navigation.open).toHaveBeenCalledWith('waze', {address: 'Av. da Liberdade 210, Lisboa, PT'});
  });

  it('asks for no route without a signal, and for one when it is back', async () => {
    agreed();
    online.mockReturnValue(false);
    const device = phone();
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toContain('No signal, so there is no route or arrival time');
    expect(device.map.route).not.toHaveBeenCalled();
    online.mockReturnValue(true);
    await act(async () => { window.dispatchEvent(new Event('online')); });
    await settle();
    expect(device.map.route).toHaveBeenCalledTimes(1);
  });

  it('asks for no route to an address without a position, and offers to turn the lookup on', async () => {
    agreed();
    const device = phone({missing: 'undecided'});
    const turnOn = vi.fn(async () => undefined);
    await mount(device, body('travelling'), {}, turnOn);
    await press('Show the route');
    expect(device.map.route).not.toHaveBeenCalled();
    device.state.missing = undefined;
    await press('Turn on map positions');
    expect(turnOn).toHaveBeenCalledTimes(1);
    expect(device.map.route).toHaveBeenCalledTimes(1);
  });

  it('says nothing of an address the member may not see, nor opens navigation to it', async () => {
    agreed();
    const device = phone({missing: 'none'});
    await mount(device, body('travelling', {address: {masked: '\u2022\u2022'}}));
    await press('Show the route');
    expect(text()).toContain('You cannot see this address');
    expect(button('Start navigation')).toBeUndefined();
  });

  it('says that an approximate position leads to the street', async () => {
    agreed();
    await mount(phone({approximate: true}), body('travelling'));
    await press('Show the route');
    expect(text()).toContain('leads to the street');
  });

  it('says the result once, and takes the arrival away once it has passed', async () => {
    agreed();
    const device = phone({route: async () => ({outcome: 'found', seconds: 60, metres: 800, arrivesAt: Date.now() + 60_000})});
    await mount(device, body('travelling'));
    await press('Show the route');
    const live = Array.from(screen()?.querySelectorAll('[role="status"]') ?? []).filter(item => plain(item.textContent).includes('You arrive at about'));
    expect(live).toHaveLength(1);
    expect(text()).toContain('800 m by car');
    const real = Date.now();
    vi.spyOn(Date, 'now').mockReturnValue(real + 61_000);
    await show('visible');
    expect(text()).not.toMatch(/About \d/);
    expect(text()).not.toContain('by car');
  });

  it('tries again by itself a route that was given up while the app was away, but not for ever', async () => {
    agreed();
    const device = phone({route: async () => ({outcome: 'later'})});
    await mount(device, body('travelling'));
    await press('Show the route');
    await settle(60);
    expect(device.map.route).toHaveBeenCalledTimes(2);
    expect(text()).toContain('could not be worked out');
    device.state.answer = async () => { throw new DeviceMapError('failed'); };
    await press('Try again');
    expect(device.map.route).toHaveBeenCalledTimes(3);
    expect(text()).toContain('could not be worked out');
  });

  it('starts the record, or takes the way back after asking once', async () => {
    agreed();
    const {cards} = await mount(phone(), body('travelling', {version: 4}), {not_going: body('planned', {version: 5}), start: body('started', {version: 5})});
    await press('Show the route');
    await press('Not going');
    expect(cards.runAction).not.toHaveBeenCalled();
    const dialog = document.querySelector('.ui-modal') ?? document;
    expect(plain(dialog.textContent)).toContain('No message is sent');
    await press('Not going', dialog);
    expect(cards.runAction).toHaveBeenCalledWith(stop, 'a', 'not_going', 4, {});
    expect(screen()).toBeNull();
    expect(button('Set off')).toBeDefined();
  });

  it('starts the record from the screen', async () => {
    agreed();
    const {cards} = await mount(phone(), body('travelling', {version: 4}), {start: body('started', {version: 5})});
    await press('Show the route');
    await press('Start', screen() ?? document);
    expect(cards.runAction).toHaveBeenCalledWith(stop, 'a', 'start', 4, {});
    expect(screen()).toBeNull();
  });

  it('offers no way back that the engine does not', async () => {
    await mount(phone(), body('travelling', {undo: null}));
    await press('Show the route');
    expect(button('Not going')).toBeUndefined();
  });

  it('sends the message again without running the action', async () => {
    agreed();
    const {cards} = await mount(phone(), body('travelling'));
    await press('Show the route');
    await press('Send message again');
    expect(messageHost.open).toHaveBeenCalledWith('+351912345678', 'On my way');
    expect(cards.runAction).not.toHaveBeenCalled();
  });
});

describe('the screen at large text', () => {
  it('scrolls whole, so its buttons stay in reach, and measures the map in pixels', () => {
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'today.css'), 'utf8');
    expect(css).toMatch(/\.today-map\.today-way \{[^}]*minmax\(160px, 1fr\)[^}]*overflow-y: auto/);
    expect(css).toMatch(/\.today-map__sheet\.today-way__sheet \{[^}]*max-height: none; overflow: visible/);
  });
});

describe('directions', () => {
  it('ask once which app to use, only among those installed, and remember it', async () => {
    const device = phone({apps: [{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}]});
    await mount(device, body('planned'));
    await press('Navigate');
    const dialog = document.querySelector('.ui-modal') as HTMLElement;
    expect(Array.from(dialog.querySelectorAll('label')).map(item => item.textContent)).toEqual(['Apple Maps', 'Waze']);
    await act(async () => { dialog.querySelectorAll('input')[1]?.click(); });
    await press('Open Waze');
    expect(device.navigation.open).toHaveBeenCalledWith('waze', {address: 'Av. da Liberdade 210, Lisboa, PT'});
    expect(readNavigationApp()).toBe('waze');
    await press('Navigate');
    expect(document.querySelector('.ui-modal')).toBeNull();
    expect(device.navigation.open).toHaveBeenCalledTimes(2);
  });

  it('ask again when the chosen app is gone, and nothing when there is only one', async () => {
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    const device = phone({apps: [{id: 'apple', name: 'Apple Maps'}, {id: 'google', name: 'Google Maps'}]});
    await mount(device, body('planned'));
    await press('Navigate');
    expect(document.querySelector('.ui-modal')).not.toBeNull();
    expect(device.navigation.open).not.toHaveBeenCalled();
    await press('Close');
    device.navigation.apps.mockResolvedValue([{id: 'apple', name: 'Apple Maps'}]);
    await press('Navigate');
    expect(device.navigation.open).toHaveBeenCalledWith('apple', expect.anything());
  });

  it('open the app once for two quick taps', async () => {
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    const device = phone();
    await mount(device, body('planned'));
    await act(async () => { button('Navigate')?.click(); button('Navigate')?.click(); });
    await settle();
    expect(device.navigation.open).toHaveBeenCalledTimes(1);
    await press('Navigate');
    expect(device.navigation.open).toHaveBeenCalledTimes(2);
  });

  it('say that the kept app did not open, and keep only one that did', async () => {
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    const device = phone();
    device.navigation.open.mockResolvedValue(false);
    await mount(device, body('planned'));
    await press('Navigate');
    const dialog = document.querySelector('.ui-modal') as HTMLElement;
    expect(plain(dialog.querySelector('[role="alert"]')?.textContent)).toContain('Waze could not be opened');
    await act(async () => { dialog.querySelectorAll('input')[1]?.click(); });
    await press('Open Google Maps');
    expect(plain(dialog.querySelector('[role="alert"]')?.textContent)).toContain('Google Maps could not be opened');
    expect(readNavigationApp()).toBe('waze');
    device.navigation.open.mockResolvedValue(true);
    await press('Open Google Maps');
    expect(readNavigationApp()).toBe('google');
    expect(document.querySelector('.ui-modal')).toBeNull();
  });

  it('are a plain link everywhere else', async () => {
    await mount(null, body('planned'));
    const link = button('Navigate') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toMatch(/^https:\/\/maps\.apple\.com\//);
    expect(link.target).toBe('_blank');
    expect(link.getAttribute('aria-describedby')).not.toBeNull();
  });
});

describe('about when the member arrives', () => {
  const card = () => plain(document.querySelector('.today-next__way p')?.textContent);
  it('is read from the shell with the card, and goes when the shell holds none', async () => {
    held = Date.now() + 600_000;
    const device = phone();
    const {answers} = await mount(device, body('travelling'));
    expect(device.map.route).not.toHaveBeenCalled();
    const time = plain(new Intl.DateTimeFormat('en', {hour: '2-digit', minute: '2-digit'}).format(held));
    expect(card()).toContain(time);
    held = null;
    answers(body('travelling', {version: 4}));
    await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); });
    await settle();
    expect(card()).toBe('');
  });
  it('is left out of a route too long for a time of the clock, which is still shown', async () => {
    agreed();
    const device = phone({route: async () => ({outcome: 'found', seconds: 108_000, metres: 2_400_000})});
    await mount(device, body('travelling'));
    await press('Show the route');
    expect(text()).toContain('30 h');
    expect(text()).toContain('2,400 km by car');
    expect(text()).not.toMatch(/arrive/i);
    expect(button('Show the route', screen() as HTMLElement)).toBeUndefined();
    expect(card()).toBe('');
  });
  it('is not asked for where no phone draws a route', async () => {
    held = Date.now() + 600_000;
    const device = phone({available: false});
    await mount(device, body('travelling'));
    expect(device.map.arrival).not.toHaveBeenCalled();
    expect(card()).toBe('');
  });
});

describe('what is known of a way', () => {
  it('goes when the member signs out of the app', async () => {
    waysOf('w', 'm').set('a', {to: 'null', leftAt: 1});
    await createDeviceSessionClient(async () => new Response('{}', {status: 500})).signOut().catch(() => undefined);
    expect(waysOf('w', 'm').size).toBe(0);
  });

  const journey = {object: stop, action: 'go', address: 'site', to: place, message: false};
  it('belongs to one address and one leaving, in memory only', () => {
    const ways = waysOf('w', 'm');
    setOff(ways, 'a', journey, 1);
    arrives(ways, 'a', journey, 9);
    expect(wayTo(waysOf('w', 'm'), 'a', journey)).toMatchObject({leftAt: 1, arrivesAt: 9});
    expect(wayTo(ways, 'a', {...journey, to: {line1: 'Elsewhere'}})).toBeUndefined();
    setOff(ways, 'a', journey, 20);
    expect(wayTo(ways, 'a', journey)?.arrivesAt).toBeUndefined();
    forgetWays();
    expect(waysOf('w', 'm').size).toBe(0);
    expect(window.localStorage.length).toBe(0);
  });
});
