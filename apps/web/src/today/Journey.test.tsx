// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapMissing, type MapRoute} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {NavigationContext, readNavigationApp, type NavigationApp, type NavigationClient, type NavigationTarget} from '../device/navigation';
import {LanguageProvider} from '../i18n';
import {DirectionsProvider} from '../objects/Directions';
import {messageHost} from '../objects/messageLink';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {createAddressLookupClient} from '../workspace/addressLookup';
import type {AppCardContribution} from '../shell/types';
import {cardBodyFromApi, type CardBody, type DashboardCardsClient} from './api';
import {TodayCards} from './TodayCards';
import {arrives, forgetWays, setOff, wayTo, waysOf} from './ways';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const stop = 'acme.rounds:stop';
const card: AppCardContribution = {id: 'acme.rounds:next', plugin: 'acme.rounds', label: 'Next stop', presentation: 'next', route: null};
const place = {label: 'Ana Silva', line1: 'Av. da Liberdade 210', locality: 'Lisboa', country: 'PT'};
const start = {name: 'start', label: 'Start', fields: []};
const undo = {name: 'not_going', label: 'Not going', fields: [], confirm: true};
type Options = {address?: unknown; undo?: unknown; version?: number};
const body = (status: 'planned' | 'travelling' | 'started', {address = place, undo: back = undo, version = 3}: Options = {}): CardBody => cardBodyFromApi({
  presentation: 'next',
  record: {id: 'a', name: 'Leak under the sink', route: `/o/${stop}/a`, version, fields: [], address},
  actions: status === 'planned' ? [{name: 'go', label: 'Set off', fields: [], message: true}, start] : status === 'travelling' ? [start] : [],
  ...(status === 'travelling' ? {journey: {object: stop, action: 'go', address: 'site', to: address, message: true, ...(back ? {undo: back} : {})}} : {}),
}, 'next');

/** The phone: its map, its directions apps, and what it was asked. */
function phone(options: {available?: boolean; missing?: MapMissing | 'none'; approximate?: boolean; route?: () => Promise<MapRoute>; apps?: NavigationApp[]} = {}) {
  let maps = 0;
  const state = {missing: options.missing, answer: options.route ?? (async (): Promise<MapRoute> => ({outcome: 'found', seconds: 840, metres: 5230}))};
  const base = (map: number): MapAnswer => ({map, change: 1, read: 0, unread: null, placed: state.missing ? [] : ['a'], unplaced: state.missing ? ['a'] : [], approximate: options.approximate ? ['a'] : [], missing: state.missing && state.missing !== 'none' ? {a: state.missing} : {}, pictureMissing: false, tapped: null, position: null});
  const map = {
    available: vi.fn(async () => options.available ?? true),
    show: vi.fn(async () => base(maps = Math.max(maps, 1))),
    view: vi.fn(async () => undefined),
    next: vi.fn((_map: number, _after: number, signal?: AbortSignal) => new Promise<MapAnswer | null>((_resolve, reject) => { signal?.addEventListener('abort', () => reject(new Error('aborted'))); })),
    position: vi.fn(async () => 'off' as const),
    route: vi.fn(async (_map: number, _record: string) => state.answer()),
    hide: vi.fn(async () => undefined),
  } satisfies DeviceMapClient;
  const navigation = {
    apps: vi.fn(async (): Promise<NavigationApp[]> => options.apps ?? ['apple', 'google', 'waze']),
    open: vi.fn(async (_app: NavigationApp, _to: NavigationTarget) => true),
  } satisfies NavigationClient;
  return {map, navigation, state};
}

let root: Root | undefined;
let container: HTMLDivElement | undefined;
let online: ReturnType<typeof vi.spyOn>;
let visibility: DocumentVisibilityState = 'visible';
beforeEach(() => {
  visibility = 'visible';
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
async function mount(device: ReturnType<typeof phone> | null, first: CardBody, after: Record<string, CardBody> = {}, turnOn?: () => Promise<void>) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  let now = first;
  const cards = {
    card: vi.fn(async () => now),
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
  return {cards, answers: (next: CardBody) => { now = next; }};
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
const agreed = () => window.localStorage.setItem('limiara.way.agreed.v1', JSON.stringify(['w:m']));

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
    expect(text()).toContain('this phone sends where it is and this address to Apple');
    expect(device.map.route).not.toHaveBeenCalled();
    await press('Show the route', screen() ?? document);
    expect(device.map.route).toHaveBeenCalledTimes(1);
    await press('Back');
    expect(screen()).toBeNull();
    expect(document.activeElement).toBe(button('Show the route'));
    await press('Show the route');
    expect(device.map.route).toHaveBeenCalledTimes(2);
  });

  it('is offered only where the phone has a map', async () => {
    await mount(phone({available: false}), body('travelling'));
    expect(button('Show the route')).toBeUndefined();
    act(() => root?.unmount());
    container?.remove();
    await mount(null, body('planned'), {go: body('travelling')});
    await press('Set off');
    expect(screen()).toBeNull();
  });

  it('says why there is no route, and navigation still works from the address', async () => {
    agreed();
    const cases: [MapRoute['outcome'], string][] = [
      ['denied', 'may not use the phone\u2019s position'], ['off', 'Check that Location Services are on'], ['imprecise', 'Allow Precise Location'],
      ['not_found', 'No route by car'], ['failed', 'could not be worked out'], ['no_pin', 'has no position on the map'], ['lookup_off', 'Looking up map positions is not turned on'],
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
    await press('Turn on address lookup');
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
    const device = phone({route: async () => ({outcome: 'found', seconds: 60, metres: 800})});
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

describe('directions', () => {
  it('ask once which app to use, only among those installed, and remember it', async () => {
    const device = phone({apps: ['apple', 'waze']});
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
    const device = phone({apps: ['apple', 'google']});
    await mount(device, body('planned'));
    await press('Navigate');
    expect(document.querySelector('.ui-modal')).not.toBeNull();
    expect(device.navigation.open).not.toHaveBeenCalled();
    await press('Close');
    device.navigation.apps.mockResolvedValue(['apple']);
    await press('Navigate');
    expect(device.navigation.open).toHaveBeenCalledWith('apple', expect.anything());
  });

  it('are a plain link everywhere else', async () => {
    await mount(null, body('planned'));
    const link = button('Navigate') as HTMLAnchorElement;
    expect(link.getAttribute('href')).toMatch(/^https:\/\/maps\.apple\.com\//);
    expect(link.target).toBe('_blank');
    expect(link.getAttribute('aria-describedby')).not.toBeNull();
  });
});

describe('what is known of a way', () => {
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
