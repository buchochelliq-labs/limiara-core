// Address fields (ADR 0041): one structured value per record, the same
// parts in every country. Only how the form orders and labels the parts,
// and how the address is written out, follows the address's country.
// Country names come from `Intl.DisplayNames` in the app's language; the
// record keeps the ISO 3166-1 alpha-2 code. Every value is data and is
// rendered as text.

import type {MessageId} from '../i18n';
import {formatLocale} from '../i18n/format';

/** The street and place parts of an address, as the API names them. */
export type PlacePart = 'line1' | 'line2' | 'locality' | 'region' | 'postcode';

/** The door's parts (ADR 0053 §3): a house or building name, a flat or other unit, and a floor, each kept as it is written. */
export type DoorPart = 'building' | 'unit' | 'floor';

/** The text parts of an address, as the API names them. */
export type AddressPart = PlacePart | DoorPart;

/** The kinds of property reference (ADR 0053 §4): a closed list, each with the rule its value follows. */
export const REFERENCE_RULES = {uprn: /^[0-9]{1,12}$/} as const;
export type ReferenceType = keyof typeof REFERENCE_RULES;

/**
 * A stored address, as the record API returns it. A reference comes with
 * its type or not at all; the type may be one added after this client,
 * which is kept and shown as it is ({@link wellFormedReference}).
 */
export type AddressValue = Partial<Record<AddressPart | 'country', string>> & {latitude?: number; longitude?: number; reference_type?: string; reference?: string};

/** The engine's limits per part (ADR 0041, ADR 0053 §3). */
export const ADDRESS_MAX_CHARS: Record<AddressPart, number> = {line1: 200, line2: 200, locality: 100, region: 100, postcode: 20, building: 100, unit: 50, floor: 20};

/** What a reference type looks like, for one this client does not know. */
const REFERENCE_TYPE_SHAPE = /^[a-z][a-z0-9_]{0,39}$/;
/** The longest reference of a type this client does not know. */
const UNKNOWN_REFERENCE_MAX = 100;
/** Characters no address text holds, as the engine refuses them: control, format, private-use and unassigned characters, and line and paragraph separators. */
const REFUSED_CHARS = /[\p{Cc}\p{Cf}\p{Co}\p{Cn}\p{Zl}\p{Zp}]/u;

/**
 * A reference and its type as they may be kept and shown, or `null`:
 *
 * - a type from {@link REFERENCE_RULES}, with a value that follows its rule;
 * - a type this client does not know (one added later), when the pair is
 *   well formed: a type of small letters, digits and underscores, and a
 *   short, trimmed value without characters an address may not hold. It is
 *   carried as it is and never edited here; the engine checks it.
 */
export function wellFormedReference(type: unknown, reference: unknown): {type: string; reference: string; known: boolean} | null {
  if (typeof type !== 'string' || typeof reference !== 'string') return null;
  if (Object.hasOwn(REFERENCE_RULES, type)) return REFERENCE_RULES[type as ReferenceType].test(reference) ? {type, reference, known: true} : null;
  if (!REFERENCE_TYPE_SHAPE.test(type)) return null;
  if (reference === '' || reference !== reference.trim() || reference.length > UNKNOWN_REFERENCE_MAX || REFUSED_CHARS.test(reference)) return null;
  return {type, reference, known: false};
}

const TEXT_PARTS = ['line1', 'line2', 'locality', 'region', 'postcode', 'building', 'unit', 'floor'] as const satisfies readonly AddressPart[];

/** The form's and the display's words, by their id in the catalogue. */
export const addressMessages = {
  line1: 'address.line1',
  line2: 'address.line2',
  country: 'address.country',
  noCountry: 'address.no_country',
  city: 'address.city',
  townOrCity: 'address.town_or_city',
  suburb: 'address.suburb',
  state: 'address.state',
  stateOrTerritory: 'address.state_or_territory',
  province: 'address.province',
  county: 'address.county',
  region: 'address.region',
  postcode: 'address.postcode',
  zipCode: 'address.zip_code',
  postalCode: 'address.postal_code',
  eircode: 'address.eircode',
  coordinates: 'address.coordinates',
  latitude: 'address.latitude',
  longitude: 'address.longitude',
  coordinatesHelp: 'address.coordinates_help',
  openInMaps: 'address.open_in_maps',
  openInMapsLabel: 'address.open_in_maps_label',
  hidden: 'address.hidden',
} as const satisfies Record<string, MessageId>;

export type AddressMessage = keyof typeof addressMessages;

/** One token of a written line: a part, or a comma that follows the part before it. */
type LineToken = AddressPart | ',';

/** How a country orders, labels and writes its addresses. */
export type AddressFormat = {
  /** The form's rows after the country, each with the parts it shows side by side. Every part appears once. */
  rows: AddressPart[][];
  /** The label of each street and place part; the door's parts are labelled the same in every country. */
  labels: Record<PlacePart, AddressMessage>;
  /** Parts the country's addresses need; the form marks them. */
  required: AddressPart[];
  /** The written lines before the country; a part no line names is written on its own line after them. */
  lines: LineToken[][];
};

/**
 * Countries that write the house number before the street, and so the
 * unit and the building before both (ADR 0053 §3); the same list as
 * `crates/platform-objects/src/address.rs`. Every other country writes the
 * street first until it is given its own rule.
 */
export const NUMBER_FIRST: readonly string[] = ['AU', 'CA', 'FR', 'GB', 'IE', 'IN', 'NZ', 'PH', 'SG', 'US', 'ZA'];

/** Number first: the unit and the floor, the building, then the street lines. */
const street: AddressPart[][] = [['unit', 'floor'], ['building'], ['line1'], ['line2']];
const streetLines: LineToken[][] = [['unit', ',', 'floor'], ['building'], ['line1'], ['line2']];
/** Street first: the building, the street with the floor and the unit after it, then the second line. */
const streetFirst: AddressPart[][] = [['building'], ['line1'], ['floor', 'unit'], ['line2']];
const streetFirstLines: LineToken[][] = [['building'], ['line1', ',', 'floor', 'unit'], ['line2']];
const baseLabels = {line1: 'line1', line2: 'line2'} as const;

/** What the form and display use for a country this table does not name. */
export const defaultAddressFormat: AddressFormat = {
  rows: [...streetFirst, ['locality'], ['region', 'postcode']],
  labels: {...baseLabels, locality: 'city', region: 'region', postcode: 'postalCode'},
  required: [],
  lines: [...streetFirstLines, ['locality', 'region', 'postcode']],
};

/** The default for a number-first country this table does not name. */
const numberFirstAddressFormat: AddressFormat = {
  ...defaultAddressFormat,
  rows: [...street, ['locality'], ['region', 'postcode']],
  lines: [...streetLines, ['locality', 'region', 'postcode']],
};

/** Postcode before the town, as most of continental Europe writes it. */
const postcodeFirst = (region: AddressMessage, regionLine: boolean, numberFirst = false): AddressFormat => {
  const lines = numberFirst ? streetLines : streetFirstLines;
  return {
    rows: [...(numberFirst ? street : streetFirst), ['postcode', 'locality'], ['region']],
    labels: {...baseLabels, locality: 'city', region, postcode: 'postcode'},
    required: [],
    lines: regionLine ? [...lines, ['postcode', 'locality'], ['region']] : [...lines, ['postcode', 'locality']],
  };
};

/** Country formats, by ISO 3166-1 alpha-2 code. */
export const addressFormats: Readonly<Record<string, AddressFormat>> = {
  GB: {
    rows: [...street, ['locality'], ['region'], ['postcode']],
    labels: {...baseLabels, locality: 'townOrCity', region: 'county', postcode: 'postcode'},
    required: ['line1', 'locality', 'postcode'],
    lines: [...streetLines, ['locality'], ['region'], ['postcode']],
  },
  IE: {
    rows: [...street, ['locality'], ['region'], ['postcode']],
    labels: {...baseLabels, locality: 'townOrCity', region: 'county', postcode: 'eircode'},
    required: ['line1', 'locality', 'region'],
    lines: [...streetLines, ['locality'], ['region'], ['postcode']],
  },
  US: {
    rows: [...street, ['locality'], ['region', 'postcode']],
    labels: {...baseLabels, locality: 'city', region: 'state', postcode: 'zipCode'},
    required: ['line1', 'locality', 'region', 'postcode'],
    lines: [...streetLines, ['locality', ',', 'region', 'postcode']],
  },
  CA: {
    rows: [...street, ['locality'], ['region', 'postcode']],
    labels: {...baseLabels, locality: 'city', region: 'province', postcode: 'postalCode'},
    required: ['line1', 'locality', 'region', 'postcode'],
    lines: [...streetLines, ['locality', 'region', 'postcode']],
  },
  AU: {
    rows: [...street, ['locality'], ['region', 'postcode']],
    labels: {...baseLabels, locality: 'suburb', region: 'stateOrTerritory', postcode: 'postcode'},
    required: ['line1', 'locality', 'region', 'postcode'],
    lines: [...streetLines, ['locality', 'region', 'postcode']],
  },
  NZ: {
    rows: [...street, ['locality', 'postcode'], ['region']],
    labels: {...baseLabels, locality: 'townOrCity', region: 'region', postcode: 'postcode'},
    required: ['line1', 'locality', 'postcode'],
    lines: [...streetLines, ['locality', 'postcode']],
  },
  FR: {...postcodeFirst('region', false, true), required: ['line1', 'postcode', 'locality']},
  PT: {...postcodeFirst('region', true), required: ['line1', 'postcode', 'locality']},
  DE: {...postcodeFirst('state', false), required: ['line1', 'postcode', 'locality']},
  NL: {...postcodeFirst('province', false), required: ['line1', 'postcode', 'locality']},
  ES: {...postcodeFirst('province', true), required: ['line1', 'postcode', 'locality']},
  IT: {
    rows: [...streetFirst, ['postcode', 'locality', 'region']],
    labels: {...baseLabels, locality: 'city', region: 'province', postcode: 'postcode'},
    required: ['line1', 'postcode', 'locality'],
    lines: [...streetFirstLines, ['postcode', 'locality', 'region']],
  },
};

export function addressFormat(country: string | undefined): AddressFormat {
  const code = country?.toUpperCase() ?? '';
  return addressFormats[code] ?? (NUMBER_FIRST.includes(code) ? numberFirstAddressFormat : defaultAddressFormat);
}

/**
 * ISO 3166-1 alpha-2 codes the engine accepts, and `XK`, in common use for
 * Kosovo; the same list as `crates/platform-objects/src/address.rs`.
 */
export const COUNTRY_CODES: readonly string[] = (
  'AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS ' +
  'BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ EC EE ' +
  'EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM ' +
  'HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC ' +
  'LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA ' +
  'NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW ' +
  'SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG TH TJ TK TL TM TN TO ' +
  'TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW'
).split(' ');

/** A country's name in `locale` (the app's own when `undefined`), or its code when the platform has no name for it. */
export function countryName(code: string, locale = formatLocale()): string {
  try {
    return new Intl.DisplayNames([locale], {type: 'region'}).of(code) ?? code;
  } catch {
    return code;
  }
}

/** Every country as an option, sorted by its name in `locale`. */
export function countryOptions(locale = formatLocale()): {code: string; name: string}[] {
  const collator = new Intl.Collator([locale]);
  return COUNTRY_CODES.map(code => ({code, name: countryName(code, locale)})).sort((a, b) => collator.compare(a.name, b.name));
}

/** A value hidden from the member (ADR 0038 §3): shown as its mask, never as an address. */
export function isMaskedValue(value: unknown): value is {masked: string} {
  return typeof value === 'object' && value !== null && !Array.isArray(value) && typeof (value as {masked?: unknown}).masked === 'string';
}

/** The stored address in `value`, or `null` when it is none (or masked). Unknown keys are left out ({@link addressDraft} carries them), and a property reference alone is no address. */
export function readAddress(value: unknown): AddressValue | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value) || isMaskedValue(value)) return null;
  const source = value as Record<string, unknown>;
  const address: AddressValue = {};
  for (const part of [...TEXT_PARTS, 'country'] as const) {
    const text = source[part];
    if (typeof text === 'string' && text.trim() !== '') address[part] = text;
  }
  // A reference is kept by its type's rule, or as it is when well formed and of a type added later.
  const {latitude, longitude} = source;
  const kept = wellFormedReference(source.reference_type, source.reference);
  if (kept) {
    address.reference_type = kept.type;
    address.reference = kept.reference;
  }
  if (typeof latitude === 'number' && typeof longitude === 'number' && Number.isFinite(latitude) && Number.isFinite(longitude)
    && Math.abs(latitude) <= 90 && Math.abs(longitude) <= 180) {
    address.latitude = latitude;
    address.longitude = longitude;
  }
  return Object.keys(address).some(key => key !== 'reference_type' && key !== 'reference') ? address : null;
}

/** The address as the lines its country writes, the country's name last. The property reference is no line. */
export function addressLines(address: AddressValue, locale?: string): string[] {
  const format = addressFormat(address.country);
  const lines: string[] = [];
  const written = new Set<AddressPart>();
  for (const line of format.lines) {
    let text = '';
    for (const token of line) {
      if (token === ',') continue;
      written.add(token);
      const part = address[token];
      if (!part) continue;
      // A comma follows a part only when another part comes after it on the line.
      text = text ? `${text}${commaBefore(line, token, address) ? ',' : ''} ${part}` : part;
    }
    if (text) lines.push(text);
  }
  // A part the country does not usually write is kept, never lost.
  for (const part of TEXT_PARTS) {
    if (!written.has(part) && address[part]) lines.push(address[part]);
  }
  if (address.country) lines.push(countryName(address.country, locale));
  return lines;
}

/** Whether the written part before `token` on `line` is followed by a comma. */
function commaBefore(line: LineToken[], token: AddressPart, address: AddressValue): boolean {
  const index = line.indexOf(token);
  for (let at = index - 1; at >= 0; at -= 1) {
    const before = line[at];
    if (before === ',') return line.slice(0, at).some(part => part !== ',' && Boolean(address[part]));
    if (address[before]) return false;
  }
  return false;
}

/** The address on one line, for lists and read-only fields. */
export function addressText(value: unknown, locale?: string): string {
  if (isMaskedValue(value)) return value.masked;
  const address = readAddress(value);
  return address ? addressLines(address, locale).join(', ') : '';
}

/**
 * Bidirectional formatting characters (U+200E, U+200F, U+202A–U+202E,
 * U+2066–U+2069) and control characters, which a maps link never carries.
 */
// eslint-disable-next-line no-control-regex
const UNSAFE_IN_LINKS = /[\u0000-\u001f\u007f-\u009f‎‏‪-‮⁦-⁩]/g;

/** A part as a link carries it: unsafe characters removed, spaces collapsed. */
export function linkSafe(text: string): string {
  return text.replace(UNSAFE_IN_LINKS, ' ').replace(/\s+/g, ' ').trim();
}

/**
 * The parts a link names, as stored and the country by its code in
 * capitals: the door where the country writes it, as the address's text
 * does (the floor and the unit together after the street, apart before
 * it), the rest in one order everywhere.
 */
function linkParts(address: AddressValue, without: readonly AddressPart[] = []): string[] {
  const safe = (part: AddressPart) => without.includes(part) ? '' : linkSafe(address[part] ?? '');
  const country = linkSafe(address.country ?? '').toUpperCase();
  const door = NUMBER_FIRST.includes(country)
    ? [safe('unit'), safe('floor'), safe('building'), safe('line1')]
    : [safe('building'), safe('line1'), [safe('floor'), safe('unit')].filter(Boolean).join(' ')];
  return [...door, safe('line2'), safe('locality'), safe('region'), safe('postcode'), country].filter(part => part !== '');
}

/** The one host web links open: a fixed https origin, never one built from data. */
export const MAPS_WEB_ORIGIN = 'https://maps.apple.com/';

/**
 * A web link to the address in Maps, or `null` when there is nothing to
 * look up. Each part is cleaned and percent-encoded on its own, so no part
 * can add a parameter, a fragment or another scheme; coordinates are only
 * numbers the API stored.
 */
export function mapsWebUrl(value: unknown): string | null {
  const address = readAddress(value);
  if (!address) return null;
  // Parts as stored, the country by its code: the same in every locale.
  const parts = linkParts(address);
  const query = parts.map(encodeURIComponent).join(',%20');
  const position = address.latitude !== undefined && address.longitude !== undefined ? `ll=${address.latitude},${address.longitude}` : '';
  if (!query && !position) return null;
  return `${MAPS_WEB_ORIGIN}?${[query ? `q=${query}` : '', position].filter(Boolean).join('&')}`;
}

/**
 * A web link to directions to the address in Maps, from wherever the
 * member is (ADR 0041 §3: the maps app works out the start, not Limiara),
 * or `null` when there is nothing to look up. Built exactly as
 * {@link mapsWebUrl}: each part cleaned and encoded on its own, the
 * coordinates only when the API stored numbers.
 */
export function mapsDirectionsUrl(value: unknown): string | null {
  const address = readAddress(value);
  if (!address) return null;
  if (address.latitude !== undefined && address.longitude !== undefined) return `${MAPS_WEB_ORIGIN}?daddr=${address.latitude},${address.longitude}`;
  const parts = linkParts(address);
  if (parts.length === 0) return null;
  return `${MAPS_WEB_ORIGIN}?daddr=${parts.map(encodeURIComponent).join(',%20')}`;
}

/** The most characters of an address the shell opens directions with. */
const DIRECTIONS_MAX = 200;
/** What a longer one is opened without, the first that is enough: a maps app finds the street, never the door. */
const LEFT_OUT: readonly (readonly AddressPart[])[] = [[], ['building'], ['building', 'unit', 'floor'], ['building', 'unit', 'floor', 'line2'], ['building', 'unit', 'floor', 'line2', 'region']];

/**
 * Where directions to the address lead, for a phone that opens them itself:
 * its coordinates, or its parts on one line, cleaned as a link's are; `null`
 * when there is nothing to look up. One too long loses whole parts, and the
 * end of its street at last, never the town, the postcode or the country.
 * Never anything else of a record.
 */
export function directionsTarget(value: unknown): {latitude: number; longitude: number} | {address: string} | null {
  const address = readAddress(value);
  if (!address) return null;
  const {latitude, longitude} = address;
  if (latitude !== undefined && longitude !== undefined) return {latitude, longitude};
  const length = (text: string) => [...text].length;
  const lines = LEFT_OUT.map(without => linkParts(address, without).join(', '));
  const fits = lines.find(line => length(line) <= DIRECTIONS_MAX);
  if (fits !== undefined) return fits ? {address: fits} : null;
  const over = length(lines[lines.length - 1] ?? '') - DIRECTIONS_MAX;
  const line1 = [...linkSafe(address.line1 ?? '')].slice(0, -over).join('');
  return {address: linkParts({...address, line1}, LEFT_OUT[LEFT_OUT.length - 1]).join(', ')};
}

/**
 * What an address form holds while it is edited: each part's text in a
 * fixed order, so a draft stays a list of strings (ADR 0036). New parts
 * are added at the end, so a draft kept before them still reads.
 *
 * The last, `extra`, is never shown: it holds, as JSON, the text parts of
 * the stored address this client does not know (parts added after it), so
 * a save sends them back unchanged instead of dropping them. The engine
 * checks them like any part.
 */
export const ADDRESS_DRAFT_KEYS = ['line1', 'line2', 'locality', 'region', 'postcode', 'country', 'latitude', 'longitude', 'building', 'unit', 'floor', 'reference_type', 'reference', 'extra'] as const;
export type AddressDraftKey = typeof ADDRESS_DRAFT_KEYS[number];

export function addressDraft(value: unknown): string[] {
  const address = readAddress(value);
  return ADDRESS_DRAFT_KEYS.map(key => {
    if (key === 'extra') return address ? carriedJson(value) : '';
    const part = address?.[key];
    return part === undefined ? '' : String(part);
  });
}

/** The keys this client reads itself: nothing carried may stand in for one. */
const KNOWN_KEYS: readonly string[] = [...TEXT_PARTS, 'country', 'latitude', 'longitude', 'reference_type', 'reference', 'masked'];
/** What a carried key looks like, as the engine names its parts. */
const CARRIED_KEY_SHAPE = /^[a-z][a-z0-9_]{0,39}$/;
/** The most parts carried, and the longest: beyond any part the engine keeps. */
const MOST_CARRIED = 20;
const CARRIED_MAX = 1_000;

/** The text parts of `source` this client does not know, by key. */
function carried(source: unknown): Record<string, string> {
  // No prototype: a key is only ever a key.
  const kept = Object.create(null) as Record<string, string>;
  if (typeof source !== 'object' || source === null || Array.isArray(source)) return kept;
  for (const [key, text] of Object.entries(source)) {
    if (typeof text !== 'string' || text.length > CARRIED_MAX || !CARRIED_KEY_SHAPE.test(key) || KNOWN_KEYS.includes(key)) continue;
    if (Object.keys(kept).length === MOST_CARRIED) break;
    kept[key] = text;
  }
  return kept;
}

function carriedJson(source: unknown): string {
  const kept = carried(source);
  return Object.keys(kept).length ? JSON.stringify(kept) : '';
}

/** The parts a draft carries for the save, read again as untrusted text. */
function carriedFromDraft(draft: unknown): Record<string, string> {
  const text = draftPart(draft, 'extra');
  if (!text) return {};
  try {
    return carried(JSON.parse(text));
  } catch {
    return {};
  }
}

/**
 * The country a locale's region names, as an ISO 3166 code, or `''` when it
 * names none ("en", "en-001") or is not a locale.
 */
export function countryFromLocale(locale: string | undefined): string {
  if (!locale) return '';
  try {
    const region = new Intl.Locale(locale).region ?? '';
    return COUNTRY_CODES.includes(region) ? region : '';
  } catch {
    return '';
  }
}

/** One part of an address draft. */
export function draftPart(draft: unknown, key: AddressDraftKey): string {
  if (!Array.isArray(draft)) return '';
  const text = draft[ADDRESS_DRAFT_KEYS.indexOf(key)];
  return typeof text === 'string' ? text : '';
}

/** A draft with one part changed. */
export function withDraftPart(draft: unknown, key: AddressDraftKey, text: string): string[] {
  const next = ADDRESS_DRAFT_KEYS.map(item => draftPart(draft, item));
  next[ADDRESS_DRAFT_KEYS.indexOf(key)] = text;
  return next;
}

/**
 * The parts that say which property the address names: typing over one
 * clears the property reference (ADR 0053 §4). The map position does not.
 */
const NAMES_THE_PROPERTY: readonly AddressDraftKey[] = ['line1', 'line2', 'building', 'unit', 'floor', 'locality', 'region', 'postcode', 'country'];

/**
 * A draft with one part changed by the member. The property reference is
 * dropped when the part is one that names the property, since the
 * reference no longer names what the address says.
 */
export function withTypedPart(draft: unknown, key: AddressDraftKey, text: string): string[] {
  let next = withDraftPart(draft, key, text);
  // An emptied address carries nothing on: what is typed next is another address.
  if (isBlankDraft(next)) next = withoutCarried(next);
  if (!NAMES_THE_PROPERTY.includes(key) || text === draftPart(draft, key)) return next;
  return withoutReference(next);
}

/** Whether no part the form shows holds text: the carried parts do not count. */
export function isBlankDraft(draft: unknown): boolean {
  return ADDRESS_DRAFT_KEYS.every(key => key === 'extra' || draftPart(draft, key).trim() === '');
}

/** A draft without the parts it carries for the save: for another address, or when the engine refuses one. */
export function withoutCarried(draft: unknown): string[] {
  return withDraftPart(draft, 'extra', '');
}

/** A draft without its property reference. */
export function withoutReference(draft: unknown): string[] {
  return withDraftPart(withDraftPart(draft, 'reference_type', ''), 'reference', '');
}

/**
 * The property reference a draft holds, as the form shows it and the save
 * sends it ({@link wellFormedReference}); `null` for none or a damaged one.
 */
export function draftReference(draft: unknown): {type: string; reference: string; known: boolean} | null {
  return wellFormedReference(draftPart(draft, 'reference_type'), draftPart(draft, 'reference'));
}

/** A coordinate as a person types it: an optional sign, digits, an optional decimal fraction. */
const DECIMAL = /^[+-]?\d+(?:\.\d+)?$/;

/**
 * The value the record API takes for a draft, or `null` when every part
 * the form shows is empty. A coordinate that is not a plain decimal (`0x5A`, `1e2`,
 * `Infinity`) is sent as typed, so the API refuses it and the form marks
 * the field invalid with its message.
 */
export function addressApiValue(draft: unknown): Record<string, unknown> | null {
  const value: Record<string, unknown> = {};
  for (const key of ADDRESS_DRAFT_KEYS) {
    // The reference and the carried parts are read below, as checked pairs.
    if (key === 'reference_type' || key === 'reference' || key === 'extra') continue;
    const text = draftPart(draft, key).trim();
    if (!text) continue;
    if (key === 'latitude' || key === 'longitude') {
      const number = DECIMAL.test(text) ? Number(text) : Number.NaN;
      value[key] = Number.isFinite(number) ? number : text;
    } else {
      value[key] = key === 'country' ? text.toUpperCase() : text;
    }
  }
  // An address the member emptied is cleared whole.
  if (Object.keys(value).length === 0) return null;
  // Only the reference the form shows is sent: a damaged pair is dropped.
  const reference = draftReference(draft);
  if (reference) {
    value.reference_type = reference.type;
    value.reference = reference.reference;
  }
  // Parts this client does not know go back as they came, never in place of one it knows.
  return {...carriedFromDraft(draft), ...value};
}
