import {NUMBER_FIRST} from '../objects/address';
import type {AddressSuggestion, FoundAddress, FoundPlace} from './addressLookup';

/**
 * The second step of finding an address (ADR 0046 §4.3): the street is
 * picked and its house number is typed. Some providers only say back the
 * number they are given; others know which numbers the street has, and
 * answer those that begin with what is typed. Both are read the same way.
 */

/** The most characters of a house number, and of the text one lookup sends. */
export const MOST_NUMBER_CHARS = 20;
const MOST_LOOKUP_CHARS = 200;
const MOST_LINE_CHARS = 200;

/** The street the member picked: the place found for it, and the words of the suggestion they tapped. */
export type PickedStreet = {place: FoundPlace; title: string};

/** Whether a place is a street without a house number, from its parts and never from its text. */
export function lacksNumber(place: FoundPlace): boolean {
  return place.street !== '' && place.number === '';
}

/** What the member typed as a house number: trimmed, with single spaces. */
export function houseNumber(typed: string): string {
  return typed.replace(/\s+/g, ' ').trim().slice(0, MOST_NUMBER_CHARS).trim();
}

/** The street line as the country writes it: "Rua Garrett 73", "10 Downing Street". */
export function streetLine(street: string, number: string, country: string): string {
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
 * The address with the number as the member typed it. The postcode is left
 * for them: a street often has several, and the street's own is that of one
 * stretch of it.
 */
export function withNumber(place: FoundPlace, number: string): FoundAddress {
  return {...addressOf(place), line1: streetLine(place.street, number, place.country), postcode: ''};
}

/** The parts of a place that go in the address box. */
export function addressOf({line1, postcode, locality, region, country}: FoundPlace): FoundAddress {
  return {line1, postcode, locality, region, country};
}

/** Words and numbers, without case or accents: "Av. 5 de Outubro, 73-A" is av, 5, de, outubro, 73, a. */
export function words(text: string): string[] {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().match(/\p{Nd}+|\p{L}+/gu) ?? [];
}

/** Where `part` starts within `whole`, word for word; -1 when it is not there. */
function indexOfWords(whole: readonly string[], part: readonly string[]): number {
  if (part.length === 0) return -1;
  return whole.findIndex((_, start) => part.every((word, offset) => whole[start + offset] === word));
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
 * What does not hold the number is left out: a street the member did not
 * pick.
 */
export function numberSuggestions(suggestions: readonly AddressSuggestion[], {place, title}: PickedStreet, number: string): NumberSuggestions {
  const wanted = words(number);
  const streets = [words(place.street), words(title)].filter(street => street.length > 0);
  const town = words(place.locality);
  const exact: AddressSuggestion[] = [];
  const here: AddressSuggestion[] = [];
  const others: AddressSuggestion[] = [];
  for (const suggestion of suggestions) {
    const said = words(suggestion.title);
    // What is left of the title without the street: a street such as "Rua 25 de Abril" has a number of its own.
    const rests = streets.flatMap(street => {
      const at = indexOfWords(said, street);
      return at < 0 ? [] : [[...said.slice(0, at), ...said.slice(at + street.length)]];
    });
    const holds = (rest: string[]) => wanted.length === 0 ? /\p{Nd}/u.test(rest.join('')) : indexOfWords(rest, wanted) >= 0;
    const begins = (rest: string[]) => wanted.length > 0 && rest.join('').startsWith(wanted.join(''));
    // A provider may write the town in either line.
    const inTown = town.length === 0 || indexOfWords(words(suggestion.subtitle), town) >= 0 || rests.some(rest => indexOfWords(rest, town) >= 0);
    if (inTown && wanted.length > 0 && rests.some(rest => rest.length === wanted.length && holds(rest))) exact.push(suggestion);
    else if (inTown && rests.some(rest => holds(rest) || begins(rest))) here.push(suggestion);
    else if (wanted.length > 0 && (rests.length > 0 ? rests : [said]).some(holds)) others.push(suggestion);
  }
  return {shown: [...exact, ...here, ...others], exact, here: exact.length + here.length};
}
