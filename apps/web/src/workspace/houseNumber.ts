import {NUMBER_FIRST} from '../objects/address';
import type {AddressSuggestion, FoundAddress, FoundPlace, ListedPlace} from './addressLookup';

/**
 * The second step of finding an address (ADR 0046 §4.3): the street is
 * picked and its house number is typed. Some providers only say back the
 * number they are given; others know which numbers the street has, and
 * answer those that begin with what is typed. Both are read the same way.
 */

/** The most characters of a house number or name, and of the text one lookup sends. */
export const MOST_NUMBER_CHARS = 60;
const MOST_LOOKUP_CHARS = 200;
const MOST_LINE_CHARS = 200;

/**
 * The street the member picked: the place found for it, and the words of
 * the suggestion they tapped. `listed` is what a list on the device says
 * of it; then the street is the list's, and only a postcode is taken from
 * the maps; `numbers` is its id for the list's own numbers, where it has
 * them. `ofPostcode` says it was found by its postcode, which stays.
 */
export type PickedStreet = {place: FoundPlace; title: string; listed?: Pick<ListedPlace, 'district' | 'shared' | 'twice' | 'area' | 'postcodes'> & {numbers?: string}; ofPostcode?: boolean};

/** The street of a row picked from a list on the device; `numbers` is what the list's numbers are asked under. */
export function listedStreet({street, locality, region, country, district, shared, twice, area, postcodes}: ListedPlace, numbers?: string): PickedStreet {
  return {place: {line1: street, street, number: '', postcode: '', locality, region, country}, title: street, listed: {district, shared, twice, ...(numbers !== undefined && {numbers, area, postcodes: postcodes ?? []})}};
}

/** The one postcode a listed street has, as far as the list knows; empty when it has several or the town has another street of its name. */
export function onlyPostcode({listed}: PickedStreet): string {
  const [only, ...others] = listed?.postcodes ?? [];
  return only !== undefined && others.length === 0 && !listed?.shared && !listed?.twice ? only : '';
}

/**
 * The place a number is asked of. A listed one has where its town is, when
 * there is another of its name, and what its postcodes begin with, when the
 * town has another street of its name.
 */
export function askedPlace({place, listed}: PickedStreet): FoundPlace {
  if (!listed) return place;
  // Those of a street with several may begin in more than one way.
  const district = listed.shared && (listed.postcodes ?? []).every(code => beginsWith(code, listed.district)) ? listed.district : '';
  return {...place, locality: [`${place.locality} ${district}`.trim(), place.region].filter(Boolean).join(', ')};
}

/** Whether a postcode is of the district that is the first part of it: "OP1" of "OP1 4NZ", not of "OP11 4NZ". */
const beginsWith = (postcode: string, district: string) => postcode.toUpperCase().startsWith(district) && !/^[\p{L}\p{N}]/u.test(postcode.slice(district.length));

/** Whether a postcode may be of a listed street: it is one of those the list has for it, or begins as the list says. */
export function isInDistrict(postcode: string, {listed}: PickedStreet): boolean {
  if (listed?.postcodes) return listed.postcodes.some(code => sameText(code, postcode));
  const district = listed?.district ?? '';
  return postcode !== '' && (district === '' || beginsWith(postcode, district));
}

/** Whether a postcode the maps found may be of a number on a listed street: they name that number and street, it is where the list has it, and no other street there has the name. */
export function isListedPostcode(found: FoundPlace, picked: PickedStreet, number: string): boolean {
  const numbered = picked.listed?.numbers !== undefined;
  return !picked.listed?.twice && sameDoor(found.number, number) && isOnStreet(found.street, picked.place.street, picked.place.country, numbered) && isInDistrict(found.postcode, picked);
}

/** Two texts with the same letters and digits: "sk4 4hy" and "SK44HY". */
export function sameText(one: string, other: string): boolean {
  return one !== '' && words(one).join('') === words(other).join('');
}

/** Two ways of writing one door: "12-A" and "12a". Numbers are never joined: "2-4" is not 24. */
export function sameDoor(one: string, other: string): boolean {
  return one !== '' && words(one).join(' ') === words(other).join(' ');
}

/**
 * An address without a street with the area it is in on its second line, by
 * the name the list shows: empty where that is the town's name too, or
 * already on the first line. `town` is the one picked, for an address that
 * does not say it yet.
 */
export function withArea(address: FoundAddress, area = '', town = ''): FoundAddress {
  const said = [address.locality, town, ...address.line1.split(',')].some(name => sameText(name, area));
  return {...address, line2: said ? '' : area};
}

/** Whether a place is a street without a house number, from its parts and never from its text. */
export function lacksNumber(place: FoundPlace): boolean {
  return place.street !== '' && place.number === '';
}

/** What the member typed as a house number: trimmed, with single spaces. */
export function houseNumber(typed: string): string {
  return typed.replace(/\s+/g, ' ').trim().slice(0, MOST_NUMBER_CHARS).trim();
}

/** The street line as the country writes it: "Rua Garrett 73", "10 Downing Street". A name is set apart: "Rose Cottage, Mill Lane". */
export function streetLine(street: string, number: string, country: string): string {
  if (number !== '' && !/\p{Nd}/u.test(number)) return (NUMBER_FIRST.includes(country) ? `${number}, ${street}` : `${street}, ${number}`).slice(0, MOST_LINE_CHARS).trim();
  return (NUMBER_FIRST.includes(country) ? `${number} ${street}` : `${street} ${number}`).slice(0, MOST_LINE_CHARS).trim();
}

/** What is asked for a number on the picked street, or `null` while nothing typed has a digit or it is too long to send. */
export function numberQuery({street, locality, country}: FoundPlace, number: string): string | null {
  if (!/\p{Nd}/u.test(number)) return null;
  const line = streetLine(street, number, country);
  const whole = [line, locality].filter(Boolean).join(', ');
  return whole.length <= MOST_LOOKUP_CHARS ? whole : line;
}

/** What is asked for the addresses of the picked street before a number is typed. */
export function streetQuery({street, locality}: FoundPlace): string {
  return [street, locality].filter(Boolean).join(', ').slice(0, MOST_LOOKUP_CHARS).trim();
}

/**
 * A house number with what the member typed after it, apart where the two
 * can be told apart: "73 2.º Dto" is number 73, floor 2.º, flat Dto. What
 * cannot be is the number as typed, without a "n.º" before it.
 */
export type Door = {number: string; floor: string; unit: string};

const HOUSE = String.raw`\p{Nd}+(?:\s?-?\s?\p{L})?(?:\s?[-/]\s?\p{Nd}+)?`;
const FLOOR = String.raw`\p{Nd}{1,3}\s?\.?\s?[ºª°](?:\s?andar)?|\p{Nd}{1,3}\s?andar|\p{Nd}{1,3}(?:st|nd|rd|th)\s?floor|r/?c|cave`;
const SIDE = String.raw`(?:dto|dta|direito|direita|esq|esquerdo|esquerda|fte|frente)\.?`;
const FLAT = String.raw`(?:flat|apt|apartment|unit|suite|loja|fração|fracção)\.?\s\S+`;
/** "n.º", "nº" or "no." before a number. */
const NUMBER_WORD = /^(?:n\.?\s?[ºª°]\.?|no\.?|n\.)\s*(?=\p{Nd})/iu;
const doors = [
  // What follows "2.º" may touch it: "2.ºDto".
  new RegExp(String.raw`^(?<number>${HOUSE})[\s,]+(?<floor>${FLOOR})(?:(?:[\s,-]+|(?<=[ºª°]))(?<unit>.+))?$`, 'iu'),
  new RegExp(String.raw`^(?<number>${HOUSE})[\s,]+(?<floor>\p{Nd}{1,3})[\s,-]*(?<unit>${SIDE})$`, 'iu'),
  new RegExp(String.raw`^(?<number>${HOUSE})[\s,]+(?<unit>${SIDE}|${FLAT})$`, 'iu'),
  new RegExp(String.raw`^(?<unit>${FLAT})[\s,]+(?<number>${HOUSE})$`, 'iu'),
];

export function doorOf(said: string): Door {
  const typed = said.replace(NUMBER_WORD, '');
  for (const door of doors) {
    const parts = door.exec(typed)?.groups;
    if (parts?.number) return {number: parts.number, floor: parts.floor ?? '', unit: (parts.unit ?? '').replace(/,$/, '')};
  }
  return {number: typed, floor: '', unit: ''};
}

/** The parts of an address a typed door fills in; none that the member did not type. */
export function doorParts({floor, unit}: Door): Pick<FoundAddress, 'floor' | 'unit'> {
  return {...(floor && {floor}), ...(unit && {unit})};
}

/**
 * The address with the number as the member typed it, its floor and flat
 * apart. The postcode is left for them: a street often has several, and
 * the street's own is that of one stretch of it.
 */
export function withNumber(place: FoundPlace, typed: string): FoundAddress {
  const door = doorOf(typed);
  return {...addressOf(place), line1: streetLine(place.street, door.number, place.country), postcode: '', ...doorParts(door)};
}

/** The parts of a place that go in the address box. */
export function addressOf({line1, postcode, locality, region, country}: FoundPlace): FoundAddress {
  return {line1, postcode, locality, region, country};
}

/** Words and numbers, without case or accents: "Av. 5 de Outubro, 73-A" is av, 5, de, outubro, 73, a. */
export function words(text: string): string[] {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().match(/\p{Nd}+|\p{L}+/gu) ?? [];
}

/** Words as in {@link words}, with each comma in its place. */
function tokens(text: string): string[] {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().match(/\p{Nd}+|\p{L}+|,/gu) ?? [];
}

/** How street names are shortened, as {@link words} reads them. No other word may stand for a longer one. */
const SHORT: ReadonlyMap<string, readonly string[]> = new Map(Object.entries({
  r: ['rua', 'rue'], av: ['avenida', 'avenue'], ave: ['avenue'], avda: ['avenida'], tv: ['travessa'], trav: ['travessa'], lg: ['largo'], lgo: ['largo'],
  pc: ['praca'], pca: ['praca'], pct: ['praceta'], est: ['estrada'], estr: ['estrada'], cc: ['calcada'], calc: ['calcada'], al: ['alameda'], bc: ['beco'], qta: ['quinta'],
  st: ['street', 'saint'], rd: ['road'], ln: ['lane'], dr: ['drive', 'doutor'], sq: ['square'], ct: ['court'], pl: ['place', 'plaza'], cl: ['close'], ter: ['terrace'],
  bd: ['boulevard'], blvd: ['boulevard'], c: ['calle'], str: ['straße'],
  eng: ['engenheiro'], prof: ['professor'], gen: ['general'], sto: ['santo'], sta: ['santa'], d: ['dom', 'dona'],
}));
const sameWord = (one: string | undefined, other: string | undefined) => one !== undefined && other !== undefined
  && (one === other || Boolean(SHORT.get(one)?.includes(other)) || Boolean(SHORT.get(other)?.includes(one)));

/** Every place where `part` is within `whole`, word for word in the same order. */
function placesOf(whole: readonly string[], part: readonly string[]): number[] {
  if (part.length === 0) return [];
  return whole.flatMap((_, start) => part.every((word, offset) => sameWord(whole[start + offset], word)) ? [start] : []);
}

/**
 * As {@link placesOf}, with where each ends, passing over the words of
 * `whole` that only join two of `part`'s. What stands around it stays, so
 * the E of number "12 E" does.
 */
function loosePlacesOf(whole: readonly string[], part: readonly string[]): [from: number, to: number][] {
  const [first, ...rest] = part;
  return whole.flatMap((word, start): [number, number][] => {
    if (!sameWord(word, first)) return [];
    let at = start + 1;
    for (const wanted of rest) {
      while (!sameWord(whole[at], wanted) && JOINING.includes(whole[at] ?? '')) at += 1;
      if (!sameWord(whole[at], wanted)) return [];
      at += 1;
    }
    return [[start, at]];
  });
}

/** Where a lone N, S, E or W beside a street's name belongs to that name: "73 N Main St" is not on Main St. */
const COMPASS_COUNTRIES = ['US', 'CA'];
const COMPASS = ['n', 's', 'e', 'w'];

/** A word of a house number: it holds a digit, or says "number". */
const numberish = (word: string) => /\p{Nd}/u.test(word) || ['n', 'no', 'nº', 'º', 'num', 'numero', 'lote', 'lt', 'km'].includes(word);

/** Words that only join the others of a street's name; the last one of a name joins nothing. */
const JOINING = ['de', 'da', 'do', 'das', 'dos', 'e'];

/**
 * What stands around `street` in a line such as "Rua Garrett 73, 2.º Esq",
 * or `null` when the line is of another street: one with more words, such
 * as "Rua Garrett Norte" or "Travessa da Rua Garrett", is another. `loose`
 * passes over joining words, which a list of official names may leave out:
 * its "Rua São Bento" is "Rua de São Bento" on the maps.
 */
function aroundStreet(line: string, street: string, country: string, loose = false): string[] | null {
  const compass = (word: string | undefined) => word !== undefined && COMPASS_COUNTRIES.includes(country) && COMPASS.includes(word);
  const [said, name] = [tokens(line), words(street)];
  const places = loose ? loosePlacesOf(said, name.filter((word, at) => at === name.length - 1 || !JOINING.includes(word)))
    : placesOf(said, name).map((at): [number, number] => [at, at + name.length]);
  for (const [at, end] of places) {
    const [before, after] = [said[at - 1], said[end]];
    if (compass(before) || compass(after)) continue;
    const starts = before === undefined || before === ',' || numberish(before) || (before.length === 1 && numberish(said[at - 2] ?? ''));
    if (starts && (after === undefined || after === ',' || numberish(after))) return [...said.slice(0, at), ...said.slice(end)].filter(word => word !== ',');
  }
  return null;
}

/** Whether an address line is on `street`. */
export function isOnStreet(line: string, street: string, country = '', loose = false): boolean {
  return aroundStreet(line, street, country, loose) !== null;
}

/** A postcode, with a short region before it or a short province after it, beside a town's name. */
const POSTCODE = String.raw`(?=[\p{Lu}\p{Nd}-]*\p{Nd})[\p{Lu}\p{Nd}-]+(?:\s(?=[\p{Lu}\p{Nd}]*\p{Nd})[\p{Lu}\p{Nd}]+)?`;
const BEFORE_TOWN = new RegExp(String.raw`^${POSTCODE}(?:\s\p{Lu}{2})?\s`, 'u');
const AFTER_TOWN = new RegExp(String.raw`(?:\s\p{Lu}{2,3})?\s${POSTCODE}$|\s\p{Lu}{2}$`, 'u');

/** Whether one part of an address, between commas, is that town, its postcode aside: "2480 Porto de Mós" is not Porto. */
function isTown(part: string, town: string): boolean {
  const [said, wanted] = [part.trim(), words(town).join(' ')];
  return [said, said.replace(BEFORE_TOWN, ''), said.replace(AFTER_TOWN, ''), said.replace(BEFORE_TOWN, '').replace(AFTER_TOWN, '')]
    .some(name => words(name).join(' ') === wanted);
}

/** The house number without the letter after it: 12 for "12A"; `null` when there is none. */
function plainNumber(number: string): string | null {
  return /^(\p{Nd}+)[\s-]*\p{L}$/u.exec(number)?.[1] ?? null;
}

/** The suggestions for a house number, in the order they are shown. */
export type NumberSuggestions = {
  shown: AddressSuggestion[];
  /** Those of that very number, on the picked street in the picked town. */
  exact: AddressSuggestion[];
  /** How many shown are on the picked street in the picked town: that number, one that begins with it, or a flat there. */
  here: number;
};

/**
 * The suggestions for `number`, the picked street in the picked town
 * first. Before a number is typed, every numbered address there is one.
 * For "12A", number 12 there is shown too, without being taken for it.
 * What does not hold the number as a house number is left out: "Rua 25 de
 * Abril" is not number 25 of anything.
 */
export function numberSuggestions(suggestions: readonly AddressSuggestion[], {place, title, listed}: PickedStreet, number: string): NumberSuggestions {
  const wanted = words(number);
  const plain = plainNumber(number);
  const exact: AddressSuggestion[] = [];
  const here: AddressSuggestion[] = [];
  const near: AddressSuggestion[] = [];
  const others: AddressSuggestion[] = [];
  for (const suggestion of suggestions) {
    // A provider may write the town in either line.
    const parts = suggestion.title.split(',');
    const named = parts.filter((part, at) => at === 0 || !isTown(part, place.locality));
    const inTown = place.locality === '' || named.length < parts.length || suggestion.subtitle.split(',').some(part => isTown(part, place.locality));
    const line = named.join(',');
    const rests = [place.street, title].map(street => aroundStreet(line, street, place.country, listed?.numbers !== undefined)).filter(rest => rest !== null);
    const holds = (rest: string[]) => wanted.length === 0 ? /\p{Nd}/u.test(rest.join('')) : placesOf(rest, wanted).length > 0;
    const begins = (rest: string[]) => wanted.length > 0 && rest.join('').startsWith(wanted.join(''));
    if (inTown && rests.some(rest => wanted.length > 0 && rest.join(' ') === wanted.join(' '))) exact.push(suggestion);
    else if (inTown && rests.some(rest => holds(rest) || begins(rest))) here.push(suggestion);
    else if (inTown && plain !== null && rests.some(rest => rest.join(' ') === plain)) near.push(suggestion);
    else if (wanted.length > 0 && (rests.length > 0 ? rests.some(holds) : holdsNumber(line, wanted, place.country))) others.push(suggestion);
  }
  return {shown: [...exact, ...here, ...near, ...others], exact, here: exact.length + here.length};
}

/** Whether a line of some other street has this house number: at its end, or before the street where the country writes it so. */
function holdsNumber(line: string, wanted: readonly string[], country: string): boolean {
  const said = tokens(line);
  return placesOf(said, wanted).some(at => {
    const after = said[at + wanted.length];
    return (at > 0 && (after === undefined || after === ',')) || (at === 0 && after !== undefined && NUMBER_FIRST.includes(country));
  });
}
