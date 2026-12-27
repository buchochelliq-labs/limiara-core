/**
 * The workspace's settings: any member reads them. `objects.manage` changes
 * the time zone (ADR 0045 E2), `workspace.settings.manage` the default
 * theme (ADR 0047 §8), `maps.settings.manage` address lookup (ADR 0046
 * §4.3) and `contacts.export.manage` Allow Add to Contacts (ADR 0052 §2).
 * A change names only the setting it changes; the server keeps the others.
 */
import {languageFetch} from '../i18n/request';

/** The platforms address lookup is decided for, one by one. */
export type AddressLookupPlatform = 'ios' | 'android' | 'web';
export const addressLookupPlatforms: readonly AddressLookupPlatform[] = ['ios', 'android', 'web'];
/**
 * What is decided: each platform's lookup of what is typed, and apart from
 * it whether an iPhone may look up the addresses saved in records too
 * (§4.4), which only `true` allows and which is off while `ios` is.
 */
export type AddressLookupDecision = AddressLookupPlatform | 'saved_ios';
/**
 * Whether address lookup is on, per platform: `true` on, `false` off, and a
 * platform left out not decided yet, which keeps lookup off.
 */
export type AddressLookupSetting = Partial<Record<AddressLookupDecision, boolean>>;
/** A change: `true` or `false` decides, `null` makes it undecided again. */
export type AddressLookupChange = Partial<Record<AddressLookupDecision, boolean | null>>;
/** The permission that changes address lookup. */
export const mapsSettingsManagePermission = 'maps.settings.manage';
/** The permission that turns Allow Add to Contacts on or off. */
export const contactsExportManagePermission = 'contacts.export.manage';

export type WorkspaceSettings = {
  /** An IANA time zone name, or `null` for the system's. */
  timeZone: string | null;
  /** The time zone in use: the chosen one, or the system's. */
  effectiveTimeZone: string;
  /** The theme members see until they choose one: a theme id, or `null` for the built-in theme. */
  defaultTheme: string | null;
  /** Address lookup per platform (ADR 0046 §4.3). */
  addressLookup: AddressLookupSetting;
  /** Allow Add to Contacts on the iPhone (ADR 0052 §2); off by default. */
  contactsExportIos: boolean;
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
  setContactsExportIos(on: boolean, expectedVersion: number): Promise<WorkspaceSettings>;
};

function addressLookupFromApi(value: unknown): AddressLookupSetting {
  const result: AddressLookupSetting = {};
  if (typeof value !== 'object' || value === null) return result;
  for (const name of [...addressLookupPlatforms, 'saved_ios'] as const) {
    const decision = (value as Record<string, unknown>)[name];
    if (typeof decision === 'boolean') result[name] = decision;
  }
  return result;
}

function fromApi(value: unknown): WorkspaceSettings {
  const body = (typeof value === 'object' && value !== null ? value : {}) as {time_zone?: unknown; effective_time_zone?: unknown; default_theme?: unknown; address_lookup?: unknown; contacts_export_ios?: unknown; version?: unknown};
  if (typeof body.effective_time_zone !== 'string' || typeof body.version !== 'number') throw new WorkspaceSettingsError('unavailable');
  return {timeZone: typeof body.time_zone === 'string' ? body.time_zone : null, effectiveTimeZone: body.effective_time_zone, defaultTheme: typeof body.default_theme === 'string' && body.default_theme !== '' ? body.default_theme : null, addressLookup: addressLookupFromApi(body.address_lookup), contactsExportIos: body.contacts_export_ios === true, version: body.version};
}

export function createWorkspaceSettingsClient(workspaceId: string, fetcher: typeof fetch = languageFetch): WorkspaceSettingsClient {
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
    setContactsExportIos: async (on, expectedVersion) => read(await fetcher(url, {method: 'PUT', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify({contacts_export_ios: on, expected_version: expectedVersion})})),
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
