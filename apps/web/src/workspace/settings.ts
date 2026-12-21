/**
 * The workspace's settings: any member reads them. `objects.manage` changes
 * the time zone (ADR 0045 E2), `workspace.settings.manage` the default
 * theme (ADR 0047 §8) and `maps.settings.manage` address lookup (ADR 0046
 * §4.3). A change names only the setting it changes; the server keeps the
 * others.
 */

/** The platforms address lookup is decided for, one by one. */
export type AddressLookupPlatform = 'ios' | 'android' | 'web';
export const addressLookupPlatforms: readonly AddressLookupPlatform[] = ['ios', 'android', 'web'];
/**
 * Whether address lookup is on, per platform: `true` on, `false` off, and a
 * platform left out not decided yet, which keeps lookup off.
 */
export type AddressLookupSetting = Partial<Record<AddressLookupPlatform, boolean>>;
/** A change: `true` or `false` decides a platform, `null` makes it undecided again. */
export type AddressLookupChange = Partial<Record<AddressLookupPlatform, boolean | null>>;
/** The permission that changes address lookup. */
export const mapsSettingsManagePermission = 'maps.settings.manage';

export type WorkspaceSettings = {
  /** An IANA time zone name, or `null` for the system's. */
  timeZone: string | null;
  /** The time zone in use: the chosen one, or the system's. */
  effectiveTimeZone: string;
  /** The theme members see until they choose one: a theme id, or `null` for the built-in theme. */
  defaultTheme: string | null;
  /** Address lookup per platform (ADR 0046 §4.3). */
  addressLookup: AddressLookupSetting;
  version: number;
};

export type WorkspaceSettingsProblem = 'invalid' | 'conflict' | 'denied' | 'unavailable';

export class WorkspaceSettingsError extends Error {
  constructor(readonly problem: WorkspaceSettingsProblem) {
    super(problem);
  }
}

export type WorkspaceSettingsClient = {
  get(signal?: AbortSignal): Promise<WorkspaceSettings>;
  update(timeZone: string | null, expectedVersion: number): Promise<WorkspaceSettings>;
  setDefaultTheme(theme: string | null, expectedVersion: number): Promise<WorkspaceSettings>;
  setAddressLookup(change: AddressLookupChange, expectedVersion: number): Promise<WorkspaceSettings>;
};

function addressLookupFromApi(value: unknown): AddressLookupSetting {
  const result: AddressLookupSetting = {};
  if (typeof value !== 'object' || value === null) return result;
  for (const platform of addressLookupPlatforms) {
    const decision = (value as Record<string, unknown>)[platform];
    if (typeof decision === 'boolean') result[platform] = decision;
  }
  return result;
}

function fromApi(value: unknown): WorkspaceSettings {
  const body = (typeof value === 'object' && value !== null ? value : {}) as {time_zone?: unknown; effective_time_zone?: unknown; default_theme?: unknown; address_lookup?: unknown; version?: unknown};
  if (typeof body.effective_time_zone !== 'string' || typeof body.version !== 'number') throw new WorkspaceSettingsError('unavailable');
  return {timeZone: typeof body.time_zone === 'string' ? body.time_zone : null, effectiveTimeZone: body.effective_time_zone, defaultTheme: typeof body.default_theme === 'string' && body.default_theme !== '' ? body.default_theme : null, addressLookup: addressLookupFromApi(body.address_lookup), version: body.version};
}

export function createWorkspaceSettingsClient(workspaceId: string, fetcher: typeof fetch = (...args) => fetch(...args)): WorkspaceSettingsClient {
  const url = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/objects/workspace-settings`;
  async function read(response: Response): Promise<WorkspaceSettings> {
    if (response.ok) return fromApi(await response.json());
    if (response.status === 400) throw new WorkspaceSettingsError('invalid');
    if (response.status === 409) throw new WorkspaceSettingsError('conflict');
    if (response.status === 403 || response.status === 404) throw new WorkspaceSettingsError('denied');
    throw new WorkspaceSettingsError('unavailable');
  }
  return {
    get: async signal => read(await fetcher(url, {signal, headers: {accept: 'application/json'}})),
    update: async (timeZone, expectedVersion) => read(await fetcher(url, {method: 'PUT', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify({time_zone: timeZone, expected_version: expectedVersion})})),
    setDefaultTheme: async (theme, expectedVersion) => read(await fetcher(url, {method: 'PUT', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify({default_theme: theme, expected_version: expectedVersion})})),
    setAddressLookup: async (change, expectedVersion) => read(await fetcher(url, {method: 'PUT', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify({address_lookup: change, expected_version: expectedVersion})})),
  };
}

/** The time zone names this browser knows, with `chosen` among them even when it does not. */
export function timeZoneNames(chosen: string | null): string[] {
  let names: string[] = [];
  try {
    names = Intl.supportedValuesOf('timeZone');
  } catch {
    names = [];
  }
  if (!names.includes('UTC')) names = [...names, 'UTC'];
  if (chosen && !names.includes(chosen)) names = [...names, chosen];
  return [...names].sort((a, b) => a.localeCompare(b, 'en'));
}
