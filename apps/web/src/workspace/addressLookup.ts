import {WorkspaceSettingsError, type AddressLookupPlatform, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

/**
 * Address lookup as the device shell answers it at
 * `/api/device/address-lookup` (ADR 0046 §4): whether the device has maps
 * to ask, whether the open workspace turned lookup on, and whether it has
 * decided at all. The browser has no such route: there it reads as not
 * available.
 */
export type AddressLookupState = {
  /** The device has maps to ask. */
  available: boolean;
  /** The workspace turned lookup on for this platform. */
  on: boolean;
  /** The workspace decided, on or off; while it has not, lookup is off and the place step may ask. */
  decided: boolean;
  /** Who suggests addresses ("Apple Maps"), as the shell names it. */
  provider: string | null;
  /** How long to wait after the last key before asking, as the shell's configuration says. */
  pauseMs: number;
  /** The fewest characters the shell sends. */
  minChars: number;
};

/** The pause and the fewest characters when the shell does not say (ADR 0046 §4.3). */
export const defaultPauseMs = 300;
export const defaultMinChars = 3;

export const notAvailable: AddressLookupState = {available: false, on: false, decided: true, provider: null, pauseMs: defaultPauseMs, minChars: defaultMinChars};

export const addressLookupStatePath = '/api/device/address-lookup';
export const addressSuggestionsPath = '/api/device/address-lookup/suggestions';
export const addressPlacePath = '/api/device/address-lookup/place';

/** Reads the device's address lookup state; anything unexpected reads as not available. */
export async function readAddressLookupState(fetcher: typeof fetch = (...args) => fetch(...args), signal?: AbortSignal): Promise<AddressLookupState> {
  try {
    const response = await fetcher(addressLookupStatePath, {signal, headers: {accept: 'application/json'}});
    if (!response.ok) return notAvailable;
    const body = await response.json() as {available?: unknown; on?: unknown; decided?: unknown; provider?: unknown; pauseMs?: unknown; minChars?: unknown};
    if (body.available !== true) return notAvailable;
    return {
      available: true,
      on: body.on === true,
      // An older shell does not say: treat it as decided, so nothing is asked.
      decided: body.decided !== false,
      provider: typeof body.provider === 'string' && body.provider !== '' ? body.provider.slice(0, 100) : null,
      pauseMs: whole(body.pauseMs, 200, 2_000) ?? defaultPauseMs,
      minChars: whole(body.minChars, 1, 20) ?? defaultMinChars,
    };
  } catch {
    return notAvailable;
  }
}

/** `value` when it is a whole number from `least` to `most`. */
function whole(value: unknown, least: number, most: number): number | null {
  return typeof value === 'number' && Number.isInteger(value) && value >= least && value <= most ? value : null;
}

/** One suggestion for what the member typed, as the maps word it. */
export type AddressSuggestion = {title: string; subtitle: string};

/**
 * The address a suggestion names, part by part, for the address box. The
 * coordinates are left out: the provider's terms do not let them be
 * stored (ADR 0046 §4.4), and the step stores what it fills in.
 */
export type FoundAddress = {line1: string; postcode: string; locality: string; region: string; country: string};

/** Why a lookup gave nothing: the shell's codes, or `unavailable` for anything else. */
export type AddressLookupProblem = 'off' | 'text_invalid' | 'too_fast' | 'daily_limit' | 'failed' | 'unavailable';

export class AddressLookupError extends Error {
  constructor(readonly problem: AddressLookupProblem) {
    super(`address lookup: ${problem}`);
    this.name = 'AddressLookupError';
  }
}

/** The device shell's address lookup, for the place step. */
export type AddressLookupClient = {
  state: (signal?: AbortSignal) => Promise<AddressLookupState>;
  suggest: (text: string, signal?: AbortSignal) => Promise<AddressSuggestion[]>;
  place: (text: string, signal?: AbortSignal) => Promise<FoundAddress | null>;
};

const problems: readonly AddressLookupProblem[] = ['off', 'text_invalid', 'too_fast', 'daily_limit', 'failed', 'unavailable'];

/** The most suggestions shown, and each part's longest, as the address field allows. */
const MOST_SUGGESTIONS = 10;
const LIMITS = {line1: 200, postcode: 20, locality: 100, region: 100, title: 200, subtitle: 200} as const;

/** A part of an answer as text: a string, without control characters, trimmed and cut to `most`. */
function text(value: unknown, most: number): string {
  if (typeof value !== 'string') return '';
  return value.replace(/[\u0000-\u001f\u007f-\u009f]/g, '').trim().slice(0, most).trim();
}

/** A suggestions answer checked as untrusted data. */
export function suggestionsFrom(body: unknown): AddressSuggestion[] {
  const list = (body as {suggestions?: unknown} | null)?.suggestions;
  if (!Array.isArray(list)) return [];
  const found: AddressSuggestion[] = [];
  for (const item of list) {
    const title = text((item as {title?: unknown} | null)?.title, LIMITS.title);
    if (!title) continue;
    found.push({title, subtitle: text((item as {subtitle?: unknown}).subtitle, LIMITS.subtitle)});
    if (found.length === MOST_SUGGESTIONS) break;
  }
  return found;
}

/** A place answer checked as untrusted data; `null` when it names nothing usable. */
export function placeFrom(body: unknown): FoundAddress | null {
  const place = (body as {place?: unknown} | null)?.place as Record<string, unknown> | null | undefined;
  if (!place || typeof place !== 'object') return null;
  // The whole value must be a code: "Portugal" cut to two letters is not one.
  const country = text(place.country, 8).toUpperCase();
  const found: FoundAddress = {
    line1: text(place.line1, LIMITS.line1),
    postcode: text(place.postcode, LIMITS.postcode),
    locality: text(place.locality, LIMITS.locality),
    region: text(place.region, LIMITS.region),
    country: /^[A-Z]{2}$/.test(country) ? country : '',
  };
  return found.line1 || found.postcode || found.locality ? found : null;
}

/** The device shell's lookup routes; nothing is cached or kept. */
export function createAddressLookupClient(fetcher: typeof fetch = (...args) => fetch(...args)): AddressLookupClient {
  const ask = async (path: string, typed: string, signal?: AbortSignal): Promise<unknown> => {
    const response = await fetcher(`${path}?${new URLSearchParams({text: typed})}`, {signal, headers: {accept: 'application/json'}});
    if (response.ok) return response.json();
    let code = '';
    try {
      code = String(((await response.json()) as {code?: unknown}).code ?? '');
    } catch {
      code = '';
    }
    const problem = problems.find(item => code === `address_lookup.${item}`);
    throw new AddressLookupError(problem ?? 'unavailable');
  };
  return {
    state: signal => readAddressLookupState(fetcher, signal),
    suggest: async (typed, signal) => suggestionsFrom(await ask(addressSuggestionsPath, typed, signal)),
    place: async (typed, signal) => placeFrom(await ask(addressPlacePath, typed, signal)),
  };
}

/**
 * Each platform's maps provider, and who what is typed is sent to (ADR
 * 0046 §4, §4.3). Only the iPhone has one yet; the others come with their
 * platforms.
 */
export const addressLookupProviders: Partial<Record<AddressLookupPlatform, {provider: string; company: string}>> = {
  ios: {provider: 'Apple Maps', company: 'Apple'},
};

/** The platforms the settings offer now: those with a provider. */
export const offeredAddressLookupPlatforms: readonly AddressLookupPlatform[] = ['ios'];

/**
 * Saves one platform's decision, unless someone already decided the
 * platform while the question was open: their decision stands and is
 * returned. A version conflict reads the settings again and tries once
 * more, with the same rule.
 */
export async function decideAddressLookup(client: WorkspaceSettingsClient, platform: AddressLookupPlatform, on: boolean): Promise<WorkspaceSettings> {
  const first = await client.get();
  if (typeof first.addressLookup[platform] === 'boolean') return first;
  try {
    return await client.setAddressLookup({[platform]: on}, first.version);
  } catch (reason) {
    if (!(reason instanceof WorkspaceSettingsError) || reason.problem !== 'conflict') throw reason;
    const again = await client.get();
    if (typeof again.addressLookup[platform] === 'boolean') return again;
    return client.setAddressLookup({[platform]: on}, again.version);
  }
}
