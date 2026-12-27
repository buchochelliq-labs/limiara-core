import type {AddressLookupPlatform} from './settings';

/**
 * Address lookup as the device shell answers it at
 * `/api/device/address-lookup` (ADR 0046 §4): whether the device has maps
 * to ask, and whether lookup is on: the default, unless the open workspace
 * turned it off. The browser has no such route: there it reads as not
 * available.
 */
export type AddressLookupState = {
  /** The device has maps to ask. */
  available: boolean;
  /** Lookup is on for this platform: the default, unless the workspace turned it off. */
  on: boolean;
  /** Who suggests addresses ("Apple Maps"), as the shell names it: `null` only where lookup is not available. */
  provider: string | null;
  /** The provider knows a street's house numbers, so they are asked for before one is typed. */
  listsNumbers: boolean;
  /** The provider cannot be asked offline; one that works on the device can. */
  needsConnection: boolean;
  /** Suggestions are asked with a country to look in first. The shell says whether, never which. */
  countryUsed: boolean;
  /** How long to wait after the last key before asking, as the shell's configuration says. */
  pauseMs: number;
  /** The fewest characters the shell sends. */
  minChars: number;
  /** The places here that are picked from a list on the device, step by step; absent where there is no list. */
  lists?: PlaceLists;
};

/** What a step picks, in the order they come (ADR 0046 §4.5). */
export type PlaceStep = 'town' | 'area' | 'street' | 'number' | 'postcode';
const placeSteps: readonly PlaceStep[] = ['town', 'area', 'street', 'number', 'postcode'];

/** A list of places on the device, as the shell describes it. Asking it sends nothing. */
export type PlaceLists = {
  /** The country its places are in, ISO 3166-1 alpha-2. */
  country: string;
  steps: PlaceStep[];
  /** Its areas are parishes and its towns municipalities, which have words of their own. */
  parishes?: boolean;
  /** Whose data it is ("Ordnance Survey"). */
  credit: string;
  /** What the data's licence asks to be shown. */
  statements: string[];
  licence: string;
  /** The fewest characters looked for in the first step. */
  minChars: number;
};

/** The parts of an address a list knows. */
export type ListedPlace = {
  street: string;
  locality: string;
  /** Where the locality is, when the list has another of its name; else empty. */
  region: string;
  country: string;
  /** What its postcodes begin with. */
  district: string;
  /** The locality has another street of this name, in another district. */
  shared: boolean;
  /** It has another in this very district, or this one goes on in another area: a postcode may be the other's. */
  twice: boolean;
  /** The rest is only of a list with numbers. The area it is in. */
  area?: string;
  number?: string;
  /** The whole postcode, when it is the only one it can be. */
  postcode?: string;
  /** All the postcodes of a street. */
  postcodes?: string[];
};

/** What people call a place, where the list says. */
export type PlaceKind = 'municipality' | 'parish';

/** One row of a list. It leads to another step, or it is of an address, or both: a street with numbers, and a number with several postcodes. */
export type PlaceRow = {
  title: string;
  /** Its name in the place's other language, or empty. */
  other: string;
  /** Where it is, as much as tells it apart. */
  line: string;
  /** It is only near what `line` says. */
  near: boolean;
  /** It was found by where it is and not by its own name. */
  around: boolean;
  /** Another in this step has its title. */
  shared: boolean;
  /** The other name it was found by. */
  foundBy?: string;
  kind?: PlaceKind;
} & ({leads: {id: string; step: PlaceStep}; place: null} | {leads: {id: string; step: PlaceStep} | null; place: ListedPlace});

/** The rows of a step, under the row picked before it. */
export type PlaceQuestion = {step: PlaceStep; under?: string; text: string; skip: number};
export type PlaceRows = {rows: PlaceRow[]; total: number};

/** The pause and the fewest characters when the shell does not say (ADR 0046 §4.3). */
export const defaultPauseMs = 300;
export const defaultMinChars = 3;

export const notAvailable: AddressLookupState = {available: false, on: false, provider: null, listsNumbers: false, needsConnection: true, countryUsed: false, pauseMs: defaultPauseMs, minChars: defaultMinChars};

export const addressLookupStatePath = '/api/device/address-lookup';
export const addressSuggestionsPath = '/api/device/address-lookup/suggestions';
export const addressPlacePath = '/api/device/address-lookup/place';
export const addressListPath = '/api/device/address-lookup/list';

/** Reads the device's address lookup state; anything unexpected reads as not available. */
export async function readAddressLookupState(fetcher: typeof fetch = (...args) => fetch(...args), signal?: AbortSignal): Promise<AddressLookupState> {
  try {
    const response = await fetcher(addressLookupStatePath, {signal, headers: {accept: 'application/json'}});
    if (!response.ok) return notAvailable;
    const body = await response.json() as {available?: unknown; on?: unknown; provider?: unknown; listsNumbers?: unknown; needsConnection?: unknown; countryUsed?: unknown; pauseMs?: unknown; minChars?: unknown; lists?: unknown};
    const listed = listsFrom(body.lists);
    const lists = listed && {lists: listed};
    // What is typed goes to whoever the shell names, so one it does not name is not used.
    if (body.available !== true || typeof body.provider !== 'string' || body.provider === '') return {...notAvailable, ...lists};
    return {
      ...lists,
      available: true,
      on: body.on === true,
      provider: body.provider.slice(0, 100),
      listsNumbers: body.listsNumbers === true,
      needsConnection: body.needsConnection !== false,
      countryUsed: body.countryUsed === true,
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

/**
 * One suggestion for what the member typed, as the maps word it. `id` is
 * the provider's own, when it has one: it goes back as it came when the
 * suggestion is picked, and is never shown or read.
 */
export type AddressSuggestion = {title: string; subtitle: string; id?: string};

/**
 * The address a suggestion names, part by part, for the address box. The
 * coordinates are left out: a provider's terms may not let them be
 * stored (ADR 0046 §4.4), and the step stores what it fills in.
 */
export type FoundAddress = {line1: string; postcode: string; locality: string; region: string; country: string} & SavedDoor;

/** The parts only an address of the workspace's own has: the maps never give them. */
type SavedDoor = {line2?: string; building?: string; unit?: string; floor?: string};

/**
 * A place as the shell answers it: the address, with its street and house
 * number apart. A street without a number has `street` and no `number`.
 */
export type FoundPlace = FoundAddress & {street: string; number: string};

/** Why a lookup gave nothing: the shell's codes, or `unavailable` for anything else. */
export type AddressLookupProblem = 'off' | 'text_invalid' | 'too_fast' | 'daily_limit' | 'failed' | 'unavailable' | 'list_changed' | 'no_list';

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
  place: (text: string, signal?: AbortSignal, id?: string) => Promise<FoundPlace | null>;
  /** A page of a step of the list of places. */
  list: (question: PlaceQuestion, signal?: AbortSignal) => Promise<PlaceRows>;
};

const problems: readonly AddressLookupProblem[] = ['off', 'text_invalid', 'too_fast', 'daily_limit', 'failed', 'unavailable', 'list_changed', 'no_list'];

/** The most suggestions shown, as the shell's own, and each part's longest, as the address field allows. */
const MOST_SUGGESTIONS = 100;
const LIMITS = {line1: 200, street: 200, number: 200, postcode: 20, locality: 100, region: 100, title: 200, subtitle: 200} as const;

/** The most characters of a suggestion's own id, as the shell's. */
const MOST_ID_CHARS = 512;

/** A suggestion's id whole, or none: cut or cleaned, it would name something else. */
function wholeId(value: unknown): string | undefined {
  if (typeof value !== 'string' || value === '' || [...value].length > MOST_ID_CHARS) return undefined;
  return /[\u0000-\u001f\u007f-\u009f]/.test(value) ? undefined : value;
}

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
    const id = wholeId((item as {id?: unknown}).id);
    found.push({title, subtitle: text((item as {subtitle?: unknown}).subtitle, LIMITS.subtitle), ...(id === undefined ? {} : {id})});
    if (found.length === MOST_SUGGESTIONS) break;
  }
  return found;
}

/** A place answer checked as untrusted data; `null` when it names nothing usable. */
export function placeFrom(body: unknown): FoundPlace | null {
  const place = (body as {place?: unknown} | null)?.place as Record<string, unknown> | null | undefined;
  if (!place || typeof place !== 'object') return null;
  // The whole value must be a code: "Portugal" cut to two letters is not one.
  const country = text(place.country, 8).toUpperCase();
  const found: FoundPlace = {
    line1: text(place.line1, LIMITS.line1),
    street: text(place.street, LIMITS.street),
    number: text(place.number, LIMITS.number),
    postcode: text(place.postcode, LIMITS.postcode),
    locality: text(place.locality, LIMITS.locality),
    region: text(place.region, LIMITS.region),
    country: /^[A-Z]{2}$/.test(country) ? country : '',
  };
  return found.line1 || found.postcode || found.locality ? found : null;
}

const placeKinds: readonly PlaceKind[] = ['municipality', 'parish'];
const isStep = (value: unknown): value is PlaceStep => placeSteps.some(step => step === value);

/** The lists the shell describes, checked as untrusted data; `null` for none, or one with no credit to show. */
function listsFrom(value: unknown): PlaceLists | null {
  const lists = value as {country?: unknown; steps?: unknown; areas?: unknown; credit?: unknown; statements?: unknown; licence?: unknown; minChars?: unknown} | null | undefined;
  if (!lists || !Array.isArray(lists.steps)) return null;
  const steps = placeSteps.filter(step => (lists.steps as unknown[]).includes(step));
  const credit = text(lists.credit, 100);
  const country = text(lists.country, 8);
  if (!steps.includes('street') || (steps.includes('postcode') && !steps.includes('number')) || credit === '' || !/^[A-Z]{2}$/.test(country)) return null;
  const statements = Array.isArray(lists.statements) ? lists.statements.map(line => text(line, 500)).filter(Boolean).slice(0, 10) : [];
  return {country, steps, ...(lists.areas === 'parish' && {parishes: true}), credit, statements, licence: text(lists.licence, 200), minChars: whole(lists.minChars, 1, 20) ?? 2};
}

/** The parts of an address in a row; `null` when it has none. Only a row of the postcodes may have no street. */
function listedFrom(value: unknown): ListedPlace | null {
  const place = value as Record<string, unknown> | null | undefined;
  if (!place || typeof place !== 'object') return null;
  const [street, country] = [text(place.street, LIMITS.street), text(place.country, 8)];
  const [area, number, postcode] = [text(place.area, LIMITS.locality), text(place.number, LIMITS.number), text(place.postcode, LIMITS.postcode)];
  if (!street && !postcode) return null;
  const postcodes = Array.isArray(place.postcodes) ? place.postcodes.slice(0, MOST_POSTCODES).map(code => text(code, LIMITS.postcode)).filter(Boolean) : [];
  return {
    street,
    locality: text(place.locality, LIMITS.locality),
    region: text(place.region, LIMITS.region),
    country: /^[A-Z]{2}$/.test(country) ? country : '',
    district: text(place.district, LIMITS.postcode),
    shared: place.shared === true,
    twice: place.twice === true,
    ...(area && {area}),
    ...(number && {number}),
    ...(postcode && {postcode}),
    ...(postcodes.length > 0 && {postcodes}),
  };
}

/** The most postcodes taken of one street. */
const MOST_POSTCODES = 1_000;

/** The most rows taken from one answer, as the shell's own. */
const MOST_ROWS = 200;

/** A page of a list checked as untrusted data. */
export function placeRowsFrom(body: unknown): PlaceRows {
  const {rows, total} = (body ?? {}) as {rows?: unknown; total?: unknown};
  const read: PlaceRow[] = [];
  for (const item of Array.isArray(rows) ? rows.slice(0, MOST_ROWS) : []) {
    const row = (item ?? {}) as Record<string, unknown>;
    const title = text(row.title, LIMITS.title);
    if (!title) continue;
    const foundBy = text(row.foundBy, LIMITS.title);
    const kind = placeKinds.find(name => name === row.kind);
    const said = {title, other: text(row.other, LIMITS.title), line: text(row.line, LIMITS.subtitle), near: row.near === true, around: row.around === true, shared: row.shared === true, ...(foundBy && {foundBy}), ...(kind && {kind})};
    const id = wholeId(row.id);
    const leads = id !== undefined && isStep(row.leadsTo) ? {id, step: row.leadsTo} : null;
    const place = listedFrom(row.place);
    if (place) read.push({...said, leads, place});
    // A number or a postcode is of an address, so a row to them says which.
    else if (leads && leads.step !== 'number' && leads.step !== 'postcode') read.push({...said, leads, place: null});
  }
  return {rows: read, total: whole(total, read.length, 10_000_000) ?? read.length};
}

/** The device shell's lookup routes; nothing is cached or kept. */
export function createAddressLookupClient(fetcher: typeof fetch = (...args) => fetch(...args)): AddressLookupClient {
  const ask = async (path: string, asked: Record<string, string>, signal?: AbortSignal): Promise<unknown> => {
    const response = await fetcher(`${path}?${new URLSearchParams(asked)}`, {signal, headers: {accept: 'application/json'}});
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
    suggest: async (typed, signal) => suggestionsFrom(await ask(addressSuggestionsPath, {text: typed}, signal)),
    place: async (typed, signal, id) => placeFrom(await ask(addressPlacePath, {text: typed, ...(id === undefined ? {} : {id})}, signal)),
    list: async ({step, under, text: typed, skip}, signal) => placeRowsFrom(await ask(addressListPath, {step, ...(under === undefined ? {} : {under}), text: typed, skip: String(skip)}, signal)),
  };
}

/**
 * Each platform's maps provider, and who what is typed is sent to (ADR
 * 0046 §4, §4.3), for the settings only: an administrator may set the
 * iPhone's lookup from another device, which has no shell to ask. The
 * address box goes by what its own shell answers. A test of the shell
 * holds the two to the same platforms, names and countries. Only the
 * iPhone has one yet.
 */
export const addressLookupProviders: Partial<Record<AddressLookupPlatform, {provider: string; company: string}>> = {
  ios: {provider: 'Apple Maps', company: 'Apple'},
};

/**
 * The countries that can be sent for suggestions there first: those listed
 * where the provider takes an area, since not every country has one, `any`,
 * or `none` where it takes no country. Every provider has an entry.
 */
export const addressLookupCountries: Partial<Record<AddressLookupPlatform, readonly string[] | 'any' | 'none'>> = {
  ios: ['AU', 'CA', 'DE', 'ES', 'FR', 'GB', 'IE', 'IT', 'NL', 'NZ', 'PT', 'US'],
};

/** The platforms the settings offer: those with a provider. */
export const offeredAddressLookupPlatforms = Object.keys(addressLookupProviders) as readonly AddressLookupPlatform[];
