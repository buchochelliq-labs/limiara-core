import {useRef, type ReactNode} from 'react';
import {Button, TextField} from '../components/ui';
import {useT} from '../i18n';
import type {PlaceRow} from './addressLookup';
import {Choice, Status} from './finderParts';
import {MOST_NUMBER_CHARS} from './houseNumber';
import type {usePlaceList} from './usePlaceList';

/** From how many postcodes on they can be shortened by typing. */
const MANY = 8;

/**
 * The postcodes an address may have, for the member to pick (ADR 0046
 * §4.5): those of a number or street that has several, or of a place's
 * addresses without a street, whose house or place is then typed here
 * (`house`). None is picked for them, and it can be left empty.
 */
export function PostcodeStep({id, title, subtitle, house, text, places, credit, theirs, oldLine, onHouse, onText, onChange, onPick, onMore, onRetry}: {
  id: {house: string; status: string; text: string; title: string; row: string};
  title: string;
  subtitle: string;
  /** What is typed for a house without a street; `null` for an address with one. */
  house: string | null;
  text: string;
  places: ReturnType<typeof usePlaceList>;
  credit: ReactNode;
  /** The member changed the first line since, so the address stays theirs. */
  theirs: boolean;
  /** What to say of a second line that may be another address's, if anything. */
  oldLine: string | false;
  onHouse: (typed: string) => void;
  onText: (typed: string) => void;
  onChange: () => void;
  onPick: (row: PlaceRow | null) => void;
  onMore: () => void;
  onRetry: () => void;
}) {
  const t = useT();
  const {rows, total, answered, searching, failed} = places;
  // Once there it stays, or the member who empties it would lose their place.
  const shortens = useRef(false);
  if (total > MANY || text !== '') shortens.current = true;
  const label = t('address_lookup.steps.postcodes');
  const none = answered && total === 0;
  const status = failed ? t('address_lookup.steps.failed')
    : searching && rows.length === 0 ? t('address_lookup.steps.loading')
      : none ? text.trim() ? t('address_lookup.steps.none', {text: text.trim()}) : t('address_lookup.steps.no_postcodes')
        : t(house === null ? 'address_lookup.steps.which_postcode' : 'address_lookup.steps.which_postcode_house');
  return <>
    <div className="address-finder__street">
      <p id={id.title}>
        <span className="address-finder__title">{title}</span>
        {subtitle && <span className="address-finder__subtitle">{subtitle}</span>}
      </p>
      <Button type="button" variant="quiet" className="address-finder__change" aria-describedby={id.title} onClick={onChange}>{t('address_lookup.number.change')}</Button>
    </div>
    {house !== null && <TextField id={id.house} label={t('address_lookup.steps.house')} value={house} maxLength={MOST_NUMBER_CHARS} autoComplete="off" onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }} onChange={event => onHouse(event.target.value)} />}
    <Status key="status" id={id.status} danger={failed} said={answered && total > 0 ? t('address_lookup.steps.count_postcodes', {total}) : ''}>{[theirs && t('address_lookup.find.kept'), status, oldLine].filter(Boolean).join(' ')}</Status>
    {failed && <Button type="button" variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button>}
    {shortens.current && <TextField id={id.text} label={t('address_lookup.steps.postcode')} placeholder={t('address_lookup.steps.shorten')} value={text} maxLength={20} autoComplete="off" onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }} onChange={event => onText(event.target.value)} />}
    <div className="address-finder__results">
      <ul className="address-finder__list" aria-label={label}>
        {rows.map((row, position) => <li key={`${position}:${row.title}`}><Choice id={`${id.row}-${position}`} title={row.title} subtitle={row.line} disabled={false} onClick={() => onPick(row)} /></li>)}
        <li><Choice title={t('address_lookup.steps.no_postcode')} subtitle={t('address_lookup.steps.no_postcode_line')} disabled={false} onClick={() => onPick(null)} /></li>
      </ul>
      {rows.length > 0 && credit}
    </div>
    {answered && rows.length > 0 && rows.length < total && <Button type="button" variant="secondary" loading={searching} onClick={onMore}>{t('address_lookup.steps.more', {shown: rows.length, total})}</Button>}
  </>;
}
