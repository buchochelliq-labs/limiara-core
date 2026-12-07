// Battery summaries that members' phones shared with the workspace
// (docs/operations/battery.md, "Sharing with the workspace"), read by
// administrators with `devices.energy.read`. Served by the kernel, never by a
// feature plugin. Every value is untrusted data: numbers that are not
// plausible read as 0, and text renders as text.

export const energyReadPermission = 'devices.energy.read';

export type SharedTotals = {
  cpuSeconds: number;
  foregroundSeconds: number;
  backgroundSeconds: number;
  writtenBytes: number;
  wifiBytes: number;
  cellularBytes: number;
};

export type SharedAction = {name: string; count: number; cpuSeconds: number; writtenBytes: number; averageSeconds: number};

export type SharedDevice = {
  id: string;
  platform: string;
  /** The device's name, only for callers who may also manage devices. */
  name: string | null;
  /** Its member, only for callers who may also manage devices. */
  member: {id: string; name: string | null} | null;
};

export type SharedDay = {
  device: SharedDevice;
  /** `YYYY-MM-DD`, in the phone's calendar. */
  day: string;
  appVersion: string;
  osVersion: string;
  model: string;
  totals: SharedTotals;
  actions: SharedAction[];
};

export type SharedEnergyPage = {
  /** The days the page covers, counted back from today. */
  days: number;
  retentionDays: number;
  data: SharedDay[];
  /** The cursor for the next page, when there is one. */
  next: string | null;
};

export type SharedEnergyError = 'denied' | 'unavailable';

export class SharedEnergyApiError extends Error {
  constructor(readonly reason: SharedEnergyError) {
    super(reason === 'denied' ? 'You cannot see the battery use devices shared.' : 'The battery use devices shared could not be loaded.');
  }
}

export type SharedEnergyClient = {
  page(query: {days: number; after?: string}, signal?: AbortSignal): Promise<SharedEnergyPage>;
};

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

function amount(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function actionFromApi(value: unknown): SharedAction | null {
  const body = record(value);
  const name = text(body.name);
  if (!name) return null;
  return {name, count: amount(body.count), cpuSeconds: amount(body.cpu_seconds), writtenBytes: amount(body.written_bytes), averageSeconds: amount(body.average_seconds)};
}

function deviceFromApi(value: unknown): SharedDevice | null {
  const body = record(value);
  const id = text(body.id);
  if (!id) return null;
  const member = record(body.member);
  const memberId = text(member.id);
  return {
    id,
    platform: text(body.platform) ?? '',
    name: text(body.name),
    member: memberId ? {id: memberId, name: text(member.name)} : null,
  };
}

/** One shared day, or null for a row without a device or a day. */
export function sharedDayFromApi(value: unknown): SharedDay | null {
  const body = record(value);
  const device = deviceFromApi(body.device);
  const day = text(body.day);
  if (!device || !day || !/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
  const totals = record(body.totals);
  return {
    device,
    day,
    appVersion: text(body.app_version) ?? '',
    osVersion: text(body.os_version) ?? '',
    model: text(body.model) ?? '',
    totals: {
      cpuSeconds: amount(totals.cpu_seconds),
      foregroundSeconds: amount(totals.foreground_seconds),
      backgroundSeconds: amount(totals.background_seconds),
      writtenBytes: amount(totals.written_bytes),
      wifiBytes: amount(totals.wifi_up_bytes) + amount(totals.wifi_down_bytes),
      cellularBytes: amount(totals.cellular_up_bytes) + amount(totals.cellular_down_bytes),
    },
    actions: (Array.isArray(body.actions) ? body.actions : [])
      .map(actionFromApi)
      .filter((action): action is SharedAction => action !== null),
  };
}

export function sharedEnergyPageFromApi(value: unknown): SharedEnergyPage {
  const body = record(value);
  return {
    days: amount(body.days),
    retentionDays: amount(body.retention_days),
    data: (Array.isArray(body.data) ? body.data : [])
      .map(sharedDayFromApi)
      .filter((day): day is SharedDay => day !== null),
    next: text(body.next),
  };
}

export function createSharedEnergyApiClient(workspaceId: string, fetcher: typeof fetch = (...args) => fetch(...args)): SharedEnergyClient {
  const base = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/devices/energy`;
  return {
    async page({days, after}, signal) {
      const query = new URLSearchParams({days: String(days)});
      if (after) query.set('after', after);
      let response: Response;
      try {
        response = await fetcher(`${base}?${query}`, {headers: {accept: 'application/json'}, credentials: 'same-origin', signal});
      } catch (error) {
        if (signal?.aborted) throw error;
        throw new SharedEnergyApiError('unavailable');
      }
      if (!response.ok) throw new SharedEnergyApiError(response.status === 403 ? 'denied' : 'unavailable');
      return sharedEnergyPageFromApi(await response.json().catch(() => ({})));
    },
  };
}

const fixtureDays: SharedDay[] = [
  {device: {id: 'dev-phone', platform: 'ios', name: "Hannah's iPhone", member: {id: 'usr-hannah', name: 'Hannah Okafor'}}, day: '2026-11-02', appVersion: '0.4.0', osVersion: '18.2', model: 'iPhone16,1',
    totals: {cpuSeconds: 42.5, foregroundSeconds: 600, backgroundSeconds: 30, writtenBytes: 2_500_000, wifiBytes: 10_000, cellularBytes: 0},
    actions: [{name: 'sync_push', count: 12, cpuSeconds: 3.2, writtenBytes: 4096, averageSeconds: 0.2}, {name: 'search', count: 4, cpuSeconds: 0.4, writtenBytes: 0, averageSeconds: 0.05}]},
  {device: {id: 'dev-other', platform: 'ios', name: 'Field phone', member: {id: 'usr-morgan', name: 'Morgan Lee'}}, day: '2026-11-02', appVersion: '0.4.0', osVersion: '17.6', model: 'iPhone14,5',
    totals: {cpuSeconds: 80, foregroundSeconds: 900, backgroundSeconds: 120, writtenBytes: 9_000_000, wifiBytes: 0, cellularBytes: 50_000},
    actions: [{name: 'sync_push', count: 30, cpuSeconds: 9.1, writtenBytes: 8192, averageSeconds: 0.4}]},
];

/** Deterministic shared days for tests and the showcase. */
export function createFixtureSharedEnergyClient(days: readonly SharedDay[] = fixtureDays): SharedEnergyClient {
  return {async page(query) { return {days: query.days, retentionDays: 90, data: days.map(day => ({...day})), next: null}; }};
}

export function resolveSharedEnergyClient(workspaceId: string): SharedEnergyClient {
  return import.meta.env.MODE === 'test' ? createFixtureSharedEnergyClient() : createSharedEnergyApiClient(workspaceId);
}
