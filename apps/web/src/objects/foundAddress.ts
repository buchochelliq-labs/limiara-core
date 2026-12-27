import type {FoundAddress} from '../workspace/addressLookup';
import {COUNTRY_CODES, draftPart, withDraftPart, withoutCarried, withoutReference, type AddressDraftKey} from './address';

/**
 * What the finder knows of the address it is about to fill in: `held` is the
 * draft when the member tapped a suggestion, and `filled` what the finder
 * itself put there last, for the street in hand. With neither, nobody can
 * have typed since.
 */
export type Since = {held?: unknown; filled?: FoundAddress};

/**
 * Whether the member changed a part since. The finder writes over a part
 * only while it holds what the finder last put there, or what it held at
 * the tap: anything else is the member's.
 */
export function isTheirs(draft: unknown, name: AddressDraftKey, {held, filled}: Since): boolean {
  if (held === undefined && filled === undefined) return false;
  const now = draftPart(draft, name);
  return !(held !== undefined && now === draftPart(held, name)) && !(filled !== undefined && now === ((filled as Partial<Record<AddressDraftKey, string>>)[name] ?? ''));
}

/**
 * An address draft with a found address filled in (ADR 0046 §4.3), its
 * parts the member's where {@link isTheirs}. A first line of theirs keeps
 * the whole draft, so that two addresses are never mixed.
 *
 * Another address replaces the old one: its map position, building, unit,
 * floor, property reference and carried parts go, since directions and the
 * door would be the old one's. A second line the member typed stays, unless
 * the address brings one: an address of the workspace's own brings its door
 * and second line.
 *
 * An address for the street just filled in (`filled`) refines it: what the
 * member typed before they tapped it stays where the address has nothing
 * for that part, except beside another town.
 *
 * A country the form only guessed (`countryChosen` false) is nobody's.
 */
export function withFoundAddress(draft: unknown, found: FoundAddress, since: Since = {}, countryChosen = true): string[] {
  let next = withDraftPart(draft, 'line1', draftPart(draft, 'line1'));
  if (isTheirs(draft, 'line1', since)) return next;
  const {filled} = since;
  const otherTown = Boolean(filled && found.locality && found.locality !== filled.locality);
  const write = (name: Exclude<keyof FoundAddress, 'line1' | 'line2'>, ofTown: boolean) => {
    if (isTheirs(draft, name, since) && (name !== 'country' || countryChosen)) return;
    const typedBefore = filled !== undefined && draftPart(draft, name) !== (filled[name] ?? '');
    if (typedBefore && !found[name] && !(ofTown && otherTown)) return;
    next = withDraftPart(next, name, found[name] ?? '');
  };
  next = withDraftPart(next, 'line1', found.line1);
  for (const name of ['postcode', 'locality', 'region'] as const) write(name, true);
  for (const name of ['building', 'unit', 'floor'] as const) write(name, false);
  if (found.line2 !== undefined) next = withDraftPart(next, 'line2', found.line2);
  if (found.country && COUNTRY_CODES.includes(found.country)) write('country', true);
  if (!filled) for (const name of ['latitude', 'longitude'] as const) if (!isTheirs(draft, name, since)) next = withDraftPart(next, name, '');
  return withoutCarried(withoutReference(next));
}
