// The phone's own map (ADR 0041 §10): the page says which records to draw
// and which rectangle it leaves free, and the native shell draws them there,
// above the page. The page sends no name, address or place, and is never
// told where the member is: only whether the phone shows them on its map.
// In a browser the shell is absent and no map is offered.

export const mapPath = '/api/device/map';
export const mapViewPath = '/api/device/map/view';
export const mapNextPath = '/api/device/map/next';
export const mapPositionPath = '/api/device/map/position';

/** The most records one map draws, as the shell bounds it. */
export const MAX_MAP_PINS = 50;
/** The most characters said of a pin beside its name, as the shell bounds it. */
export const MAX_PIN_DETAIL = 120;

/** How a pin looks: the one to go to, finished, ended without being finished, or any other. */
export type PinLook = 'next' | 'finished' | 'stopped' | 'other';

/** A record to draw; `detail` is what VoiceOver says of it beside its number and name. */
export type MapPin = {record: string; look: PinLook; detail: string};

export type MapFrame = {x: number; y: number; width: number; height: number};
export type MapView = {frame: MapFrame; covered: boolean; selected: number | null};

/** The map as the shell answers it. */
export type MapAnswer = {
  map: number;
  /** Counts what changed; the next change is asked for after it. */
  change: number;
  /** The records with a pin, by id. */
  placed: string[];
  /** The phone could not load the picture under the pins. */
  pictureMissing: boolean;
  /** The record whose pin the member tapped. */
  tapped: string | null;
};

/** Whether the phone shows the member where they are. Where that is, is never said. */
export type MapPosition = 'shown' | 'off' | 'denied';

/** Why a request came to nothing: each has its own message. */
export type MapFailure = 'locked' | 'gone' | 'not_available' | 'failed';

export class DeviceMapError extends Error {
  constructor(readonly reason: MapFailure) {
    super(reason);
  }
}

export type DeviceMapClient = {
  /** Whether this device draws maps; `false` whenever it does not say so. */
  available(signal?: AbortSignal): Promise<boolean>;
  /** Draws `pins` in their order, in the place of `map`'s when it is still shown. */
  show(object: string, address: string, pins: readonly MapPin[], map?: number): Promise<MapAnswer>;
  view(map: number, view: MapView): Promise<void>;
  /** Waits a while for a change after `after`; `null` when there was none. */
  next(map: number, after: number, signal?: AbortSignal): Promise<MapAnswer | null>;
  /** Shows the member where they are, or hides it. The phone asks them first, once. */
  position(map: number, shown: boolean): Promise<MapPosition>;
  hide(map: number): Promise<void>;
};

const record = (value: unknown): Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
const count = (value: unknown): value is number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;

function answerFrom(value: unknown): MapAnswer {
  const body = record(value);
  if (!count(body.map) || !count(body.change)) throw new DeviceMapError('failed');
  return {
    map: body.map,
    change: body.change,
    placed: Array.isArray(body.placed) ? body.placed.filter((id): id is string => typeof id === 'string') : [],
    pictureMissing: body.picture_missing === true,
    tapped: typeof body.tapped === 'string' ? body.tapped : null,
  };
}

const failures: Record<string, MapFailure> = {
  'device.map_locked': 'locked',
  'device.map_gone': 'gone',
  'device.map_not_available': 'not_available',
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
    throw new DeviceMapError((typeof code === 'string' ? failures[code] : undefined) ?? 'failed');
  }
  const read = (response: Response): Promise<unknown> => response.json().catch(() => { throw new DeviceMapError('failed'); });
  return {
    async available(signal) {
      try {
        return record(await read(await send(mapPath, {signal}))).available === true;
      } catch {
        return false;
      }
    },
    async show(object, address, pins, map) {
      return answerFrom(await read(await send(mapPath, {method: 'POST'}, {...(map === undefined ? {} : {map}), object, address, pins: pins.slice(0, MAX_MAP_PINS)})));
    },
    async view(map, {frame, covered, selected}) {
      await send(mapViewPath, {method: 'PUT'}, {map, frame, covered, selected});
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
    async hide(map) {
      await send(`${mapPath}?map=${map}`, {method: 'DELETE'});
    },
  };
}
