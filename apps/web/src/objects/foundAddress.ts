import type {FoundAddress} from '../workspace/addressLookup';
import {COUNTRY_CODES, draftPart, withDraftPart, withoutCarried, withoutReference} from './address';

/**
 * What the finder filled in before, for the same street: `filled` is that
 * address, and `tapped` says that the member chose the new one from a list,
 * rather than typing its number.
 */
export type SameStreet = {filled: FoundAddress; tapped: boolean};

/**
 * An address draft with a found address filled in (ADR 0046 §4.3).
 *
 * Another address replaces the old one: its map position, building, unit,
 * floor, property reference and carried parts go, since directions and the
 * door would be the old one's. A second line the member typed stays, unless
 * the address brings one: an address of the workspace's own brings its door
 * and second line.
 *
 * A number for the street just filled in (`since`) refines it: the street
 * line changes, and a part the member has changed since stays theirs,
 * except where they tapped an address that has that part.
 */
export function withFoundAddress(draft: unknown, found: FoundAddress, since?: SameStreet): string[] {
  let next: unknown = draft;
  const write = (name: Exclude<keyof FoundAddress, 'line1' | 'line2'>) => {
    const theirs = since !== undefined && draftPart(draft, name) !== (since.filled[name] ?? '');
    if (!theirs || (since.tapped && found[name])) next = withDraftPart(next, name, found[name] ?? '');
  };
  next = withDraftPart(next, 'line1', found.line1);
  for (const name of ['postcode', 'locality', 'region', 'building', 'unit', 'floor'] as const) write(name);
  if (found.line2 !== undefined) next = withDraftPart(next, 'line2', found.line2);
  if (found.country && COUNTRY_CODES.includes(found.country)) write('country');
  if (!since) for (const name of ['latitude', 'longitude'] as const) next = withDraftPart(next, name, '');
  return withoutCarried(withoutReference(next));
}
