// The phone's own map (ADR 0041 §10): the page says which records to draw
// and which rectangle it leaves free, and the native shell draws them there,
// above the page. The page sends no name, address or place, and is never
// told where the member is: only whether the phone shows them on its map.
// In a browser the shell is absent and no map is offered.

export const mapPath = '/api/device/map';
export const mapViewPath = '/api/device/map/view';
export const mapNextPath = '/api/device/map/next';
export const mapPositionPath = '/api/device/map/position';
export const mapRoutePath = '/api/device/map/route';
export const mapWaysPath = '/api/device/map/ways';

/** The most records one map draws, as the shell bounds it. */
export const MAX_MAP_PINS = 50;
/** The most characters said of a pin beside its name, as the shell bounds it. */
export const MAX_PIN_DETAIL = 120;

/** How a pin looks: the one to go to, finished, ended without being finished, or any other. */
export type PinLook = 'next' | 'finished' | 'stopped' | 'other';

/** A record to draw; `detail` is what VoiceOver says of it beside its number and name. */
export type MapPin = {record: string; look: PinLook; detail: string};

export type MapFrame = {x: number; y: number; width: number; height: number};
export type MapView = {frame: MapFrame; covered: boolean; /** The record whose pin is drawn larger. */ selected: string | null};

/** Why the shell does not know which records have a pin. */
export type MapUnread = 'loading' | 'locked' | 'not_available' | 'failed';

/** Why the phone has no position for an address without saved coordinates (ADR 0046 §4.4). */
export type MapMissing = 'looking' | 'not_found' | 'waiting' | 'off' | 'undecided';

/** The map as the shell answers it. */
export type MapAnswer = {
  map: number;
  /** Counts what changed; the next change is asked for after it. */
  change: number;
  /** Counts the times the records may have changed since the map was first shown: with a higher one, the page's own list is old. */
  read: number;
  /** Why it is not known which records have a pin; `null` when it is. */
  unread: MapUnread | null;
  /** The records with a pin, by id; none while that is not known. */
  placed: string[];
  /** The records read and found without a position. One in neither is not read yet. */
  unplaced: string[];
  /** Those of `placed` that are only near their address, such as on its street. */
  approximate: string[];
  /** Why those of `unplaced` have no position, by id, where the phone looks addresses up. */
  missing: Record<string, MapMissing>;
  /** The phone could not load the picture under the pins. */
  pictureMissing: boolean;
  /** The record whose pin the member tapped. */
  tapped: string | null;
  /** Said once when the phone stopped showing the member without being asked to, and why. */
  position: Exclude<MapPosition, 'shown'> | null;
};

/** Whether the phone shows the member where they are. Where that is, is never said. */
export type MapPosition = 'shown' | 'off' | 'denied';

/**
 * The way by car to a record, once it was asked for: how long and how far,
 * or why there is none. Where it starts is never said. `later` is one the
 * phone gave up because the app was not in front, `not_allowed` one the
 * member did not say yes to, and `too_many` one more than the shell asks for
 * in a while. `arrivesAt` is about when the member arrives, in milliseconds,
 * as the shell holds it from then on; none for a way of more than 12 hours.
 */
export type MapRouteMissing = 'denied' | 'off' | 'imprecise' | 'not_found' | 'failed' | 'later' | 'lookup_off' | 'no_pin' | 'not_allowed' | 'too_many';
export type MapRoute = {outcome: 'found'; seconds: number; metres: number; arrivesAt?: number} | {outcome: MapRouteMissing};

/** Why a request came to nothing: the phone ended the map, or did not do as asked. */
export type MapFailure = 'gone' | 'failed';

export class DeviceMapError extends Error {
  constructor(readonly reason: MapFailure, readonly code?: unknown) {
    super(reason);
  }
}

/** The member's yes to ways from where they are, and who the phone's maps then send that to, as the shell names it. */
export type MapWays = {allowed: boolean; company: string};

export type DeviceMapClient = {
  /** Whether this device draws maps; `null` when the shell gave no answer, which is not a no. */
  available(signal?: AbortSignal): Promise<boolean | null>;
  /**
   * Whether this member said yes, in this workspace, to the phone sending
   * where it is for a way they ask for, and to whom; `null` when it draws no
   * map or does not say. The shell keeps the yes, and asks for no way without it.
   */
  ways(signal?: AbortSignal): Promise<MapWays | null>;
  /** Keeps that yes, or takes it back; it fails when it could not be kept. */
  allowWays(allowed: boolean): Promise<void>;
  /**
   * Draws `pins`, or none, in their order. `page` is a word the page makes up
   * for its session with the phone's map: with it again, they take the place
   * of those before. `approximate` is what VoiceOver says of a pin that is
   * only near its address; with `retry`, addresses that could not be looked
   * up are tried again now.
   */
  show(page: string, object: string, address: string, pins: readonly MapPin[], lookup: {approximate: string; retry: boolean}): Promise<MapAnswer>;
  /** Of two that cross on the way, the one with the higher `turn` stays. */
  view(map: number, turn: number, view: MapView): Promise<void>;
  /** Waits a while for a change after `after`; `null` when there was none. */
  next(map: number, after: number, signal?: AbortSignal): Promise<MapAnswer | null>;
  /** Shows the member where they are, or hides it. The phone asks them first, once. */
  position(map: number, shown: boolean): Promise<MapPosition>;
  /** Draws the way from where the phone is to `record`'s pin, once. The phone asks the member for their position first, if it has not. */
  route(map: number, record: string): Promise<MapRoute>;
  /** About when the member arrives at `record`, in milliseconds, as the shell holds it now; `null` when it is not known or has passed. */
  arrival(record: string, signal?: AbortSignal): Promise<number | null>;
  /** Ends the map shown with the word `page`, also one still being drawn. */
  hide(page: string): Promise<void>;
};

const record = (value: unknown): Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
const count = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;

const ids = (value: unknown): string[] => Array.isArray(value) ? value.filter((id): id is string => typeof id === 'string') : [];

const unreads: readonly MapUnread[] = ['loading', 'locked', 'not_available', 'failed'];

const missings: readonly MapMissing[] = ['looking', 'not_found', 'waiting', 'off', 'undecided'];
const routeMissings: readonly MapRouteMissing[] = ['denied', 'off', 'imprecise', 'not_found', 'later'];
const missingFrom = (value: unknown): Record<string, MapMissing> => Object.fromEntries(Object.entries(record(value)).flatMap(([id, why]) => {
  const known = missings.find(reason => reason === why);
  return known ? [[id, known]] : [];
}));

function answerFrom(value: unknown): MapAnswer {
  const body = record(value);
  if (!count(body.map) || !count(body.change)) throw new DeviceMapError('failed');
  return {
    map: body.map,
    change: body.change,
    read: count(body.read) ? body.read : 0,
    unread: body.unread === undefined || body.unread === null ? null : unreads.find(reason => reason === body.unread) ?? 'failed',
    placed: ids(body.placed),
    unplaced: ids(body.unplaced),
    approximate: ids(body.approximate),
    missing: missingFrom(body.missing),
    pictureMissing: body.picture_missing === true,
    tapped: typeof body.tapped === 'string' ? body.tapped : null,
    position: body.position === 'off' || body.position === 'denied' ? body.position : null,
  };
}

/** Stands in where the device has no maps to draw with: it has none, and draws nothing. */
export const noDeviceMap: DeviceMapClient = {
  available: async () => false,
  ways: async () => null,
  allowWays: async () => { throw new DeviceMapError('failed'); },
  show: () => new Promise(() => undefined),
  view: async () => undefined,
  next: async () => null,
  position: async () => 'off',
  route: async () => ({outcome: 'failed'}),
  arrival: async () => null,
  hide: async () => undefined,
};

export function createDeviceMapClient(fetcher: typeof fetch = (...args) => fetch(...args)): DeviceMapClient {
  async function send(path: string, init: RequestInit = {}, json?: unknown): Promise<Response> {
    let response: Response;
    try {
      response = await fetcher(path, {
        ...init, cache: 'no-store',
        headers: {Accept: 'application/json', ...(json === undefined ? {} : {'Content-Type': 'application/json'})},
        ...(json === undefined ? {} : {body: JSON.stringify(json)}),
      });
    } catch {
      throw new DeviceMapError('failed');
    }
    if (response.ok) return response;
    const code = record(await response.json().catch(() => ({}))).code;
    throw new DeviceMapError(code === 'device.map_gone' ? 'gone' : 'failed', code);
  }
  const read = (response: Response): Promise<unknown> => response.json().catch(() => { throw new DeviceMapError('failed'); });
  return {
    async available(signal) {
      try {
        return record(await read(await send(mapPath, {signal}))).available === true;
      } catch {
        return null;
      }
    },
    async ways(signal) {
      const {available, ways_allowed: allowed, company} = record(await read(await send(mapPath, {signal})));
      return available === true && typeof company === 'string' && company !== '' ? {allowed: allowed === true, company: company.slice(0, 100)} : null;
    },
    async allowWays(allowed) {
      await send(mapWaysPath, {method: 'PUT'}, {allowed});
    },
    async show(page, object, address, pins, {approximate, retry}) {
      return answerFrom(await read(await send(mapPath, {method: 'POST'}, {page, object, address, pins: pins.slice(0, MAX_MAP_PINS), approximate, retry})));
    },
    async view(map, turn, {frame, covered, selected}) {
      await send(mapViewPath, {method: 'PUT'}, {map, turn, frame, covered, selected});
    },
    async next(map, after, signal) {
      const response = await send(`${mapNextPath}?map=${map}&after=${after}`, {signal});
      return response.status === 204 ? null : answerFrom(await read(response));
    },
    async position(map, shown) {
      const {position} = record(await read(await send(mapPositionPath, {method: 'POST'}, {map, shown})));
      if (position !== 'shown' && position !== 'off' && position !== 'denied') throw new DeviceMapError('failed');
      return position;
    },
    async route(map, pin) {
      let body: Record<string, unknown>;
      try {
        body = record(await read(await send(mapRoutePath, {method: 'POST'}, {map, record: pin})));
      } catch (error) {
        const code = error instanceof DeviceMapError ? error.code : undefined;
        if (code === 'device.map_lookup_off') return {outcome: 'lookup_off'};
        if (code === 'device.map_no_pin') return {outcome: 'no_pin'};
        if (code === 'device.map_ways_not_allowed') return {outcome: 'not_allowed'};
        if (code === 'device.map_too_many_routes') return {outcome: 'too_many'};
        throw error;
      }
      const {outcome, seconds, metres, arrives_at: arrives} = body;
      if (outcome === 'found' && count(seconds) && count(metres)) return {outcome, seconds, metres, ...(count(arrives) ? {arrivesAt: arrives * 1000} : {})};
      return {outcome: routeMissings.find(reason => reason === outcome) ?? 'failed'};
    },
    async arrival(pin, signal) {
      const known = record(record(await read(await send(`${mapRoutePath}?record=${encodeURIComponent(pin)}`, {signal}))).arrival).arrives_at;
      return count(known) ? known * 1000 : null;
    },
    async hide(page) {
      await send(`${mapPath}?page=${encodeURIComponent(page)}`, {method: 'DELETE'});
    },
  };
}
