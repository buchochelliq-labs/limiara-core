// A member's own widgets on an app's Today (ADR 0048 §3 to §5): the routes
// that list, make, change and delete them. Only the member sees and changes
// their widgets; the server plans each query as them when it is saved and
// every time it is shown.

import {languageFetch} from '../i18n/request';
import type {WidgetKind} from './widgetQuery';

/** The most widgets a member may make on one app (`MAX_PERSONAL_WIDGETS`). */
export const MAX_PERSONAL_WIDGETS = 30;
/** The longest widget name (`MAX_WIDGET_LABEL`). */
export const MAX_WIDGET_LABEL = 80;
/** The longest comparison label (`MAX_COMPARE_LABEL`). */
export const MAX_WIDGET_COMPARE_LABEL = 40;
/** The longest widget query (`MAX_WIDGET_QUERY`). */
export const MAX_WIDGET_QUERY = 4000;

export type PersonalWidget = {
  id: string;
  kind: WidgetKind;
  label: string;
  query: string;
  fields: string[];
  compare: {query: string; label: string} | null;
};

export type PersonalWidgetInput = Omit<PersonalWidget, 'id'>;

/**
 * Why a widget could not be read or kept: `unusable` is a query that does
 * not plan for the member (an object or field they cannot read), `invalid`
 * a widget of the wrong shape, `limit` an app holding the most widgets a
 * member may make, `missing` a widget or app that is not there,
 * `server_only` a synced device, which keeps no widgets of its own, and
 * `unavailable` anything else.
 */
export type WidgetFailure = 'unusable' | 'invalid' | 'limit' | 'missing' | 'server_only' | 'unavailable';

export class WidgetError extends Error {
  constructor(readonly reason: WidgetFailure) {
    super(`The widget could not be kept (${reason}).`);
  }
}

export type PersonalWidgetsClient = {
  list(appId: string, signal?: AbortSignal): Promise<PersonalWidget[]>;
  create(appId: string, input: PersonalWidgetInput): Promise<PersonalWidget>;
  update(appId: string, id: string, input: PersonalWidgetInput): Promise<PersonalWidget>;
  remove(appId: string, id: string): Promise<void>;
};

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);
const kinds: readonly WidgetKind[] = ['count', 'list', 'next'];
const isText = (value: unknown, max: number): value is string => typeof value === 'string' && value.length > 0 && value.length <= max;

/** One widget as the server answers it, as inert data; anything of another shape is dropped. */
export function widgetFromApi(value: unknown): PersonalWidget | undefined {
  if (!isRecord(value)) return undefined;
  const kind = kinds.find(known => known === value.kind);
  if (!kind || !isText(value.id, 100) || !isText(value.label, MAX_WIDGET_LABEL) || !isText(value.query, MAX_WIDGET_QUERY)) return undefined;
  const fields = Array.isArray(value.fields) ? value.fields.filter((field): field is string => isText(field, 200)).slice(0, 3) : [];
  const compare = isRecord(value.compare) && isText(value.compare.query, MAX_WIDGET_QUERY) && isText(value.compare.label, MAX_WIDGET_COMPARE_LABEL)
    ? {query: value.compare.query, label: value.compare.label}
    : null;
  return {id: value.id, kind, label: value.label, query: value.query, fields, compare};
}

async function failure(response: Response): Promise<WidgetError> {
  let body: unknown;
  try { body = await response.json(); } catch { /* no problem body */ }
  const code = isRecord(body) && typeof body.code === 'string' ? body.code : '';
  const issues = isRecord(body) && Array.isArray(body.errors) ? body.errors : [];
  const issue = (wanted: string) => issues.some(item => isRecord(item) && item.code === wanted);
  if (response.status === 404) return new WidgetError('missing');
  if (response.status === 403 && code === 'sync.server_only') return new WidgetError('server_only');
  if (response.status === 409 && code === 'dashboards.widgets_limit_reached') return new WidgetError('limit');
  if (response.status === 400 && issue('dashboards.widget_unusable')) return new WidgetError('unusable');
  if (response.status === 400) return new WidgetError('invalid');
  return new WidgetError('unavailable');
}

/** The widget routes over HTTP: the server's, or a local workspace's on the device, which answers the same paths. */
export function createPersonalWidgetsApiClient(workspaceId: string, fetcher: typeof fetch = languageFetch): PersonalWidgetsClient {
  const widgets = (appId: string) => `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/apps/${encodeURIComponent(appId)}/widgets`;
  async function send(url: string, init: RequestInit): Promise<unknown> {
    let response: Response;
    try {
      response = await fetcher(url, {...init, credentials: 'same-origin', cache: 'no-store'});
    } catch (error) {
      if (init.signal?.aborted) throw error;
      throw new WidgetError('unavailable');
    }
    if (!response.ok) throw await failure(response);
    if (response.status === 204) return undefined;
    try {
      return await response.json();
    } catch {
      throw new WidgetError('unavailable');
    }
  }
  const json = {accept: 'application/json', 'content-type': 'application/json'};
  const kept = (body: unknown) => {
    const widget = widgetFromApi(body);
    if (!widget) throw new WidgetError('unavailable');
    return widget;
  };
  return {
    async list(appId, signal) {
      const body = await send(widgets(appId), {headers: {accept: 'application/json'}, signal});
      const found = isRecord(body) && Array.isArray(body.widgets) ? body.widgets : [];
      return found.map(widgetFromApi).filter((widget): widget is PersonalWidget => widget !== undefined);
    },
    async create(appId, input) {
      return kept(await send(widgets(appId), {method: 'POST', headers: json, body: JSON.stringify(input)}));
    },
    async update(appId, id, input) {
      return kept(await send(`${widgets(appId)}/${encodeURIComponent(id)}`, {method: 'PUT', headers: json, body: JSON.stringify(input)}));
    },
    async remove(appId, id) {
      await send(`${widgets(appId)}/${encodeURIComponent(id)}`, {method: 'DELETE', headers: {accept: 'application/json'}});
    },
  };
}
