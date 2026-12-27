import {Button} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import type {PlaceRow, PlaceStep} from './addressLookup';

/**
 * One place picked on the way to a street (ADR 0046 §4.5): the row's id
 * and the step it leads to. `line` says where it is, when its name is not
 * the only one. `whole` is all of the town, whatever the area.
 */
export type Crumb = {name: string; line?: string; id: string; step: PlaceStep; whole?: boolean};

/** A row's name, with the one in its other language beside it. */
export const rowName = ({title, other}: PlaceRow) => other ? `${title} (${other})` : title;

/** A place with where it is, when its name alone does not say which. */
export const placeOf = ({name, line}: Crumb) => [name, line].filter(Boolean).join(', ');

/**
 * The places picked so far. Each goes back to its own step; the first goes
 * back to the search box. The last is where the member is, and can take the
 * focus once what they used is gone.
 */
export function Trail({id, start, crumbs, disabled, onBack}: {id: string; start: string; crumbs: readonly Crumb[]; disabled: boolean; onBack: (kept: number) => void}) {
  const t = useT();
  const said = (crumb: Crumb) => crumb.whole ? t('address_lookup.steps.all_of', {place: crumb.name}) : placeOf(crumb);
  return <nav className="address-finder__trail" aria-label={t('address_lookup.steps.trail')}>
    <ol>
      {[start, ...crumbs.map(said)].map((name, at) => <li key={`${at}:${name}`}>
        {at === crumbs.length
          ? <span id={id} tabIndex={-1} aria-current="step">{name}</span>
          : <Button type="button" variant="quiet" className="address-finder__step" disabled={disabled} onClick={() => onBack(at)}>{name}</Button>}
      </li>)}
    </ol>
  </nav>;
}

const leadsTo: Partial<Record<PlaceStep, MessageId>> = {area: 'address_lookup.steps.to_area', street: 'address_lookup.steps.to_street'};

/** What stands under a row's name: where it is and, in the first step, what comes next. */
export function useRowLine(first: boolean): (row: PlaceRow) => string {
  const t = useT();
  return row => {
    const next = first && row.leads ? leadsTo[row.leads.step] : undefined;
    return [row.near ? t('address_lookup.steps.near', {place: row.line}) : row.line, next && t(next)].filter(Boolean).join(' · ');
  };
}
