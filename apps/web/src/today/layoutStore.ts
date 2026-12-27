// Where a member's arrangement of Today is kept (ADR 0048 §5): in the
// workspace, per member and app, through `.../apps/{app}/layout`, so it
// follows them to their other devices and into a local workspace's file
// and backups. A host that does not serve the route yet (a synced device,
// until arrangements sync: ADR 0048 §10, slice 5) keeps it in this
// device's storage, as Today did before. Everything read back is checked
// here and is never more than ids and sizes: it adds no widget and grants
// nothing.

import {languageFetch} from '../i18n/request';
import {isWidgetSize, MAX_STORED_CARD_ID, MAX_STORED_CARD_IDS, readCardLayout, writeCardLayout, type CardLayout, type CardLayoutScope, type WidgetSize} from './layout';

/**
 * Why the workspace's copy could not be used: `unserved` is a host that does
 * not keep arrangements (it refuses or does not know the route), `invalid`
 * an answer of another shape, `unavailable` anything else (offline, say).
 */
export type LayoutFailure = 'unserved' | 'invalid' | 'unavailable';

export class DashboardLayoutError extends Error {
  constructor(readonly reason: LayoutFailure) {
    super(`The arrangement could not be read or kept (${reason}).`);
  }
}

/** The member's own arrangement of an app's Today, as the workspace keeps it. */
export type DashboardLayoutClient = {
  /** The member's arrangement, or `undefined` when they keep the app's own. */
  get(appId: string, signal?: AbortSignal): Promise<CardLayout | undefined>;
  put(appId: string, layout: CardLayout): Promise<void>;
  reset(appId: string): Promise<void>;
};

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const isId = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length <= MAX_STORED_CARD_ID;

/** The workspace's answer as an arrangement; anything of another shape is `invalid`. */
export function layoutFromApi(body: unknown): CardLayout | undefined {
  if (!isRecord(body) || typeof body.arranged !== 'boolean' || !Array.isArray(body.widgets) || !Array.isArray(body.hidden)) throw new DashboardLayoutError('invalid');
  if (!body.arranged) return undefined;
  if (body.widgets.length > MAX_STORED_CARD_IDS || body.hidden.length > MAX_STORED_CARD_IDS) throw new DashboardLayoutError('invalid');
  const order: string[] = [];
  const sizes: Record<string, WidgetSize> = {};
  for (const widget of body.widgets) {
    if (!isRecord(widget) || !isId(widget.id) || !isWidgetSize(widget.size)) throw new DashboardLayoutError('invalid');
    if (sizes[widget.id] !== undefined) continue;
    order.push(widget.id);
    sizes[widget.id] = widget.size;
  }
  if (!body.hidden.every(isId)) throw new DashboardLayoutError('invalid');
  return {order, hidden: [...new Set(body.hidden as string[])], sizes};
}

/**
 * An arrangement as the workspace keeps it: every card it names once, in
 * order, each with its size (a pinned card's place is ignored on reading).
 */
export function layoutToApi(layout: CardLayout): {widgets: {id: string; size: WidgetSize}[]; hidden: string[]} {
  const ids = [...new Set([...layout.order, ...Object.keys(layout.sizes)])].slice(0, MAX_STORED_CARD_IDS);
  return {
    widgets: ids.map(id => ({id, size: layout.sizes[id] ?? 'medium'})),
    hidden: [...new Set(layout.hidden)].slice(0, MAX_STORED_CARD_IDS),
  };
}

/** The workspace route over HTTP: the server's, or the device bridge's, which answers the same paths. */
export function createDashboardLayoutClient(workspaceId: string, fetcher: typeof fetch = languageFetch): DashboardLayoutClient {
  const url = (appId: string) => `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/apps/${encodeURIComponent(appId)}/layout`;
  async function send(input: string, init: RequestInit, signal?: AbortSignal): Promise<Response> {
    let response: Response;
    try {
      response = await fetcher(input, {...init, credentials: 'same-origin', cache: 'no-store', signal});
    } catch (error) {
      if (signal?.aborted) throw error;
      throw new DashboardLayoutError('unavailable');
    }
    // A host without the route, or one that leaves it to the server.
    if (response.status === 403 || response.status === 404 || response.status === 405) throw new DashboardLayoutError('unserved');
    if (!response.ok) throw new DashboardLayoutError(response.status === 400 ? 'invalid' : 'unavailable');
    return response;
  }
  return {
    async get(appId, signal) {
      const response = await send(url(appId), {headers: {accept: 'application/json'}}, signal);
      let body: unknown;
      try { body = await response.json(); } catch { throw new DashboardLayoutError('invalid'); }
      return layoutFromApi(body);
    },
    async put(appId, layout) {
      await send(url(appId), {method: 'PUT', headers: {accept: 'application/json', 'content-type': 'application/json'}, body: JSON.stringify(layoutToApi(layout))});
    },
    async reset(appId) {
      await send(url(appId), {method: 'DELETE', headers: {accept: 'application/json'}});
    },
  };
}

/** Where an arrangement was found or kept. */
export type LayoutHome = 'workspace' | 'device';

export type LayoutPersistence = {
  /** The arrangement to show, and where it is kept. */
  load(signal?: AbortSignal): Promise<{layout: CardLayout | undefined; home: LayoutHome}>;
  /** Keeps an arrangement, or forgets it with `undefined`; where it went. Throws when it could not be kept anywhere. */
  save(layout: CardLayout | undefined): Promise<LayoutHome>;
};

/**
 * The workspace's copy where the host serves it, else this device's. A
 * member who arranged Today on this device before arrangements moved to the
 * workspace keeps that arrangement until they next change it, when it moves
 * to the workspace and leaves the device.
 */
export function createLayoutPersistence(scope: CardLayoutScope, client: DashboardLayoutClient): LayoutPersistence {
  let home: LayoutHome | undefined;
  const onDevice = (layout: CardLayout | undefined): LayoutHome => {
    if (!writeCardLayout(scope, layout)) throw new DashboardLayoutError('unavailable');
    return 'device';
  };
  return {
    async load(signal) {
      try {
        const kept = await client.get(scope.appId, signal);
        home = 'workspace';
        return {layout: kept ?? readCardLayout(scope), home};
      } catch (error) {
        if (signal?.aborted) throw error;
        // Offline, the device's copy is what there is; the next save tries the workspace again.
        if (error instanceof DashboardLayoutError && error.reason === 'unserved') home = 'device';
        return {layout: readCardLayout(scope), home: 'device'};
      }
    },
    async save(layout) {
      if (home === 'device') return onDevice(layout);
      try {
        if (layout === undefined) await client.reset(scope.appId);
        else await client.put(scope.appId, layout);
      } catch (error) {
        if (error instanceof DashboardLayoutError && error.reason === 'unserved') {
          home = 'device';
          return onDevice(layout);
        }
        throw error;
      }
      home = 'workspace';
      // The device's older copy has moved; a failure to forget it changes nothing shown.
      writeCardLayout(scope, undefined);
      return 'workspace';
    },
  };
}
