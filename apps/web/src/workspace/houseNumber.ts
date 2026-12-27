import {NUMBER_FIRST} from '../objects/address';
import type {AddressSuggestion, FoundAddress, FoundPlace} from './addressLookup';

/**
 * The second step of finding an address (ADR 0046 §4.3): the street is
 * picked and its house number is typed. The maps cannot list a street's
 * numbers; they only say back the one that is typed.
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

/**
 * The suggestions for `number`, the picked street in the picked town first.
 * Those that do not say the number back are left out: they are streets the
 * member did not pick. `exact` is how many are of the picked street and
 * town; with none, the maps do not know that number there.
 */
export function numberSuggestions(suggestions: readonly AddressSuggestion[], {place, title}: PickedStreet, number: string): {shown: AddressSuggestion[]; exact: number} {
  const wanted = words(number);
  const streets = [words(place.street), words(title)].filter(street => street.length > 0);
  const town = words(place.locality);
  const exact: AddressSuggestion[] = [];
  const others: AddressSuggestion[] = [];
  for (const suggestion of suggestions) {
    const said = words(suggestion.title);
    // What is left of the title without the street: a street such as "Rua 25 de Abril" has a number of its own.
    const rests = streets.flatMap(street => {
      const at = indexOfWords(said, street);
      return at < 0 ? [] : [[...said.slice(0, at), ...said.slice(at + street.length)]];
    });
    const inTown = town.length === 0 || indexOfWords(words(suggestion.subtitle), town) >= 0;
    if (inTown && rests.some(rest => rest.length === wanted.length && indexOfWords(rest, wanted) === 0)) exact.push(suggestion);
    else if ((rests.length > 0 ? rests : [said]).some(rest => indexOfWords(rest, wanted) >= 0)) others.push(suggestion);
  }
  return {shown: [...exact, ...others], exact: exact.length};
}
