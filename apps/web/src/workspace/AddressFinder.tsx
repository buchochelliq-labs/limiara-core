import {createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode} from 'react';
import {Button, TextField} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {AddressLookupError, notAvailable, type AddressLookupClient, type AddressLookupProblem, type AddressLookupState, type AddressSuggestion, type FoundAddress} from './addressLookup';
import {addressOf, doorOf, doorParts, houseNumber, lacksNumber, MOST_NUMBER_CHARS, numberQuery, numberSuggestions, streetQuery, withNumber, type PickedStreet} from './houseNumber';
import {draftPart} from '../objects/address';
import {isTheirs, type Since} from '../objects/foundAddress';
import {SavedAddressesContext, type SavedAddress} from './savedAddresses';
import type {AddressLookupPlatform} from './settings';
import {useSuggestions} from './useSuggestions';
import './addressLookup.css';

/**
 * What the place step needs for address lookup (ADR 0046 §4.3): the
 * shell's lookup routes. The shell gives it inside the device app only; a
 * browser has none, and the step offers only typing. Whether lookup is on
 * is the workspace's setting, which the shell reads.
 */
export type AddressLookupContextValue = {
  client: AddressLookupClient;
  platform?: AddressLookupPlatform;
  /** Turns lookup on for the workspace; absent for a member who may not. */
  turnOn?: () => Promise<void>;
};

export const AddressLookupContext = createContext<AddressLookupContextValue | null>(null);

const problemMessage: Record<Exclude<AddressLookupProblem, 'too_fast' | 'text_invalid'>, MessageId> = {
  off: 'address_lookup.find.off',
  daily_limit: 'address_lookup.find.daily_limit',
  failed: 'address_lookup.find.failed',
  unavailable: 'address_lookup.find.failed',
};

/** The most characters the shell's place route accepts. */
const MOST_PLACE_CHARS = 200;

/** The text that names a suggestion, for asking its parts: its title, then as much of the subtitle as fits. */
export function placeQuery(suggestion: AddressSuggestion): string {
  return [suggestion.title, suggestion.subtitle].filter(Boolean).join(', ').slice(0, MOST_PLACE_CHARS).trim();
}

const online = () => typeof navigator === 'undefined' || navigator.onLine !== false;

/** Where the address that was filled in came from, for the line that says so. */
type Filled = 'maps' | 'typed' | 'saved' | 'kept';
const filledMessage: Record<Filled, MessageId> = {
  maps: 'address_lookup.find.filled',
  typed: 'address_lookup.number.filled',
  saved: 'address_lookup.saved.filled',
  kept: 'address_lookup.find.kept',
};

/** What is being filled in: a suggestion by its place in the list. */
type Filling = {step: 'street' | 'number'; position: number};

/**
 * Finds an address with the provider the shell names, beside the fields the member can
 * always type in themselves: on a place step, and in every address input. No
 * question is asked, since lookup is on by default and the workspace's
 * setting turns it off (Settings → Address lookup).
 *
 * - What the member types in the box is sent, after the shell's pause and
 *   at least its fewest characters, and so is the suggestion they tap. The
 *   list of suggestions says where they come from. (The shell may add a
 *   country; the page neither sends nor knows it, only whether one is used.)
 * - Picking a suggestion asks for its parts. One with a house number is
 *   handed to `onFound`, which fills the address in for the member to check
 *   and edit.
 * - One that is a street without a number is filled in too, and keeps the
 *   finder open: the street stays, and the member types the number. Each
 *   key of it goes into the address at once, without the street's postcode,
 *   so that Next, Save, a draft and the question on closing go by what is
 *   seen. Each number is also suggested on
 *   that street as it is typed, one lookup for each pause. A provider that
 *   knows the street's numbers is asked for them first. The street's
 *   addresses saved in the workspace are offered below. The number can be
 *   used as typed, or left out, without asking the maps.
 * - Offline, no search is offered and nothing is queued, unless the
 *   provider works without a connection. A street picked before that stays,
 *   with the number to use as typed.
 *
 * `address` is the draft as it stands. The finder writes over a part only
 * while it holds what the finder last put there, or what it held at the
 * tap: `onFound` is told both (`since`), and applies them with
 * `withFoundAddress`. Once the first line is the member's, the address
 * stays as it is and the finder says so. While the draft holds the postcode
 * the maps gave for the street alone, a line says that it may differ by
 * number.
 */
export function AddressFinder({address: draft, onFound}: {address: unknown; onFound: (address: FoundAddress, since?: Since) => void}) {
  const context = useContext(AddressLookupContext);
  const findSaved = useContext(SavedAddressesContext);
  const t = useT();
  const id = useId();
  const [inputId, numberId, streetId, filledId] = [id, `${id}-number`, `${id}-street`, `${id}-filled`];
  const section = useRef<HTMLElement>(null);
  const [lookup, setLookup] = useState<AddressLookupState | null>(null);
  const [isOnline, setOnline] = useState(online);
  const [typed, setTyped] = useState('');
  const [street, setStreet] = useState<PickedStreet | null>(null);
  const [typedNumber, setTypedNumber] = useState('');
  const [saved, setSaved] = useState<SavedAddress[]>([]);
  const [problem, setProblem] = useState<AddressLookupProblem | null>(null);
  const [filling, setFilling] = useState<Filling | null>(null);
  const [filled, setFilled] = useState<Filled | null>(null);
  // What was filled in last for the street in hand, which its number refines; `null` when the member's own line was left alone.
  const [last, setLast] = useState<FoundAddress | null>(null);
  // The postcode of the street just filled in with no number.
  const [streetPostcode, setStreetPostcode] = useState('');
  const pending = useRef<AbortController | null>(null);
  // Where focus goes once what the member used is gone from the page.
  const focusNext = useRef<string | null>(null);
  // The caller's latest `onFound`, so an answer that arrives after the member
  // typed elsewhere in the step fills the address into what they typed.
  const found = useRef(onFound);
  found.current = onFound;
  // Never undefined, which would say that nobody can have typed since.
  const latest = useRef(draft ?? []);
  latest.current = draft ?? [];
  const client = context?.client;

  const read = useCallback((signal?: AbortSignal) => {
    if (!client) return;
    client.state(signal).then(state => { if (!signal?.aborted) setLookup(state); }, () => { if (!signal?.aborted) setLookup(notAvailable); });
  }, [client]);
  useEffect(() => {
    const controller = new AbortController();
    read(controller.signal);
    return () => controller.abort();
  }, [read]);
  useEffect(() => {
    const changed = () => setOnline(online());
    window.addEventListener('online', changed);
    window.addEventListener('offline', changed);
    return () => { window.removeEventListener('online', changed); window.removeEventListener('offline', changed); };
  }, []);
  useEffect(() => () => pending.current?.abort(), []);

  const on = Boolean(lookup?.available && lookup.on);
  // Used up or turned off: nothing more is asked from this step.
  const stopped = problem === 'daily_limit' || problem === 'off';
  const reachable = isOnline || lookup?.needsConnection === false;
  const mayAsk = on && reachable && !stopped;
  const pauseMs = lookup?.pauseMs ?? 300;
  const minChars = lookup?.minChars ?? 3;
  const text = typed.trim();
  const number = houseNumber(typedNumber);
  // The maps know houses, not the floors and flats typed after them.
  const door = doorOf(number);
  const streets = useSuggestions({client, query: mayAsk && !street && text.length >= minChars ? text : null, pauseMs, onProblem: setProblem});
  // A provider that knows the street's numbers is asked for them before one is typed.
  const lists = lookup?.listsNumbers ?? false;
  const numberText = street && (lists && number === '' ? streetQuery(street.place) : numberQuery(street.place, door.number));
  const numbers = useSuggestions({client, query: mayAsk ? numberText : null, pauseMs, onProblem: setProblem});

  const [pickedStreet, pickedTown] = [street?.place.street ?? '', street?.place.locality ?? ''];
  useEffect(() => {
    setSaved([]);
    if (!findSaved || !pickedStreet) return;
    const controller = new AbortController();
    // Without them the step still works, so a failure is not the member's to deal with.
    findSaved(pickedStreet, pickedTown, controller.signal).then(list => { if (!controller.signal.aborted) setSaved(list); }, () => undefined);
    return () => controller.abort();
  }, [findSaved, pickedStreet, pickedTown]);

  useEffect(() => {
    const target = focusNext.current;
    focusNext.current = null;
    if (!target) return;
    // A member who went on typing elsewhere keeps their place.
    const now = document.activeElement;
    if (now && now !== document.body && !section.current?.contains(now)) return;
    document.getElementById(target)?.focus();
  }, [street, filled]);

  if (!context || !client || !lookup || !lookup.available || !lookup.on) return null;
  if (!reachable && !street) return null;
  const provider = lookup.provider ?? '';

  /** Hands an address over, unless the first line is the member's since; says whether it did. */
  const hand = (address: FoundAddress, since: Since) => {
    if (isTheirs(latest.current, 'line1', since)) return false;
    found.current(address, since);
    return true;
  };
  /** Fills in the number typed for the street in hand. */
  const refine = (address: FoundAddress) => last !== null && hand(address, {filled: last});
  /** Goes back to an empty search box, and says what was filled in. */
  const close = (from: Filled, postcode = '') => {
    pending.current?.abort();
    setFilling(null);
    setLast(null);
    focusNext.current = filledId;
    setFilled(from);
    setStreetPostcode(postcode);
    setStreet(null);
    setTyped('');
    setTypedNumber('');
    streets.clear();
    numbers.clear();
  };
  const choose = async (suggestion: AddressSuggestion, at: Filling) => {
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    const held = latest.current;
    const fill = (address: FoundAddress, from: Filled, filled?: FoundAddress | null) => close(hand(address, {held, ...(filled && {filled})}) ? from : 'kept');
    setFilling(at);
    setProblem(null);
    try {
      const place = await client.place(placeQuery(suggestion), controller.signal, suggestion.id);
      if (controller.signal.aborted) return;
      if (!place) { setProblem('failed'); return; }
      if (at.step === 'number' && street) {
        // The town alone says nothing of the street and number in hand.
        if (!place.street) fill({...withNumber(street.place, number), line1: numberSuggestions([suggestion], street, door.number).exact.length > 0 ? withNumber(street.place, number).line1 : suggestion.title}, 'typed', last);
        // The number typed was suggested, but the address leaves it out; or another was, and only its line says which.
        else if (!lacksNumber(place)) fill({...addressOf(place), ...doorParts(door)}, 'maps', last);
        else if (numberSuggestions([suggestion], street, door.number).exact.length > 0) fill(withNumber(place, number), 'typed', last);
        else fill({...addressOf(place), line1: suggestion.title, postcode: '', ...doorParts(door)}, 'maps', last);
        return;
      }
      if (!lacksNumber(place)) { fill(addressOf(place), 'maps'); return; }
      // The street is filled in at once, for its number to refine.
      setLast(hand(addressOf(place), {held}) ? addressOf(place) : null);
      setFilled(null);
      focusNext.current = numberId;
      setTypedNumber('');
      setStreet({place, title: suggestion.title});
    } catch (reason) {
      if (controller.signal.aborted) return;
      setProblem(reason instanceof AddressLookupError && reason.problem !== 'too_fast' && reason.problem !== 'text_invalid' ? reason.problem : 'failed');
    } finally {
      if (!controller.signal.aborted) setFilling(null);
    }
  };
  /** Back to the search box as it was: its suggestions are still there, and nothing is asked again. What was filled in stays until another is picked. */
  const change = () => {
    pending.current?.abort();
    setFilling(null);
    if (!stopped) setProblem(null);
    focusNext.current = inputId;
    setStreet(null);
    setTypedNumber('');
    numbers.clear();
  };
  const retype = () => { setFilled(null); if (!stopped) setProblem(null); };

  const shownProblem = problem && problem !== 'too_fast' && problem !== 'text_invalid' ? problemMessage[problem] : null;
  // Said while the draft still holds it: a number may be added in the first line too.
  const ofStreet = (postcode: string) => postcode !== '' && draftPart(draft, 'postcode') === postcode && t('address_lookup.number.street_postcode');
  const failed = problem === 'failed' || problem === 'unavailable';
  const list = (step: Filling['step'], suggestions: AddressSuggestion[]) => suggestions.length > 0 && <div className="address-finder__results">
    <ul className="address-finder__list" aria-label={t.accessibleName('address_lookup.find.suggestions', {provider})}>
      {suggestions.map((suggestion, position) => <li key={`${position}:${suggestion.title}:${suggestion.subtitle}`}>
        <Choice title={suggestion.title} subtitle={suggestion.subtitle} loading={filling?.step === step && filling.position === position} disabled={filling !== null} onClick={() => void choose(suggestion, {step, position})} />
      </li>)}
    </ul>
    <p className="address-finder__source" aria-hidden="true">{t('address_lookup.find.suggestions', {provider})}</p>
  </div>;

  if (street) {
    const {shown, exact, here} = numberSuggestions(numbers.found, street, door.number);
    const offered = number === '' && !lists ? [] : shown;
    // The number as typed is offered once the maps have no better answer: not known there, or not to be asked.
    const unasked = !mayAsk || failed || numberQuery(street.place, door.number) === null;
    const asTyped = number !== '' && (unasked || (numbers.answered && exact.length === 0));
    // Asked with no country, the maps may know the number and not have been asked well.
    const unknown: MessageId = lookup.countryUsed ? 'address_lookup.number.none' : 'address_lookup.number.none_no_country';
    const searching = numbers.searching && offered.length === 0;
    const status = shownProblem ? t(shownProblem, {provider})
      : !reachable ? t('address_lookup.number.offline')
        : searching ? t('address_lookup.find.searching')
          : number !== '' && numbers.answered && here === 0 ? t(unknown, {provider, number: door.number}) : '';
    const theirs = last === null || isTheirs(draft, 'line1', {filled: last});
    const settled = number !== '' && (unasked || numbers.answered);
    const only = numbers.answered && exact.length === 1 ? exact[0] : undefined;
    return <section ref={section} className="address-finder" aria-label={t('address_lookup.find.label')}>
      <div className="address-finder__street">
        <p id={streetId}>
          <span className="address-finder__title">{street.place.street}</span>
          {street.place.locality && <span className="address-finder__subtitle">{street.place.locality}</span>}
        </p>
        <Button type="button" variant="quiet" className="address-finder__change" aria-describedby={streetId} onClick={change}>{t('address_lookup.number.change')}</Button>
      </div>
      <TextField
        id={numberId}
        label={t('address_lookup.number.label')}
        value={typedNumber}
        maxLength={MOST_NUMBER_CHARS}
        autoComplete="off"
        aria-describedby={streetId}
        aria-busy={numbers.searching || undefined}
        onKeyDown={event => {
          if (event.key !== 'Enter') return;
          event.preventDefault();
          if (only && filling === null) void choose(only, {step: 'number', position: 0});
        }}
        onChange={event => {
          const next = houseNumber(event.target.value);
          setTypedNumber(event.target.value);
          if (next !== number) {
            // An address asked for under the old number is no longer wanted.
            pending.current?.abort();
            setFilling(null);
            const address = next === '' ? addressOf(street.place) : withNumber(street.place, next);
            if (refine(address)) setLast(address);
          }
          retype();
        }}
      />
      <Status key="status" danger={failed} count={numbers.answered ? offered.length : 0}>{[status, theirs ? t('address_lookup.find.kept') : settled && t('address_lookup.number.filled'), ofStreet(street.place.postcode)].filter(Boolean).join(' ')}</Status>
      {list('number', offered)}
      <div className="address-finder__other">
        {asTyped && <Button type="button" variant="secondary" disabled={filling !== null} onClick={() => close(refine(withNumber(street.place, number)) ? 'typed' : 'kept')}>{t('address_lookup.number.as_typed', {number})}</Button>}
        <Button type="button" variant="quiet" disabled={filling !== null} onClick={() => close(refine(addressOf(street.place)) ? 'maps' : 'kept', street.place.postcode)}>{t('address_lookup.number.no_number')}</Button>
      </div>
      {saved.length > 0 && <div className="address-finder__saved">
        <p id={`${id}-saved`} className="address-finder__heading">{t('address_lookup.saved.title')}</p>
        <div className="address-finder__results">
          <ul className="address-finder__list" aria-labelledby={`${id}-saved`}>
            {saved.map(entry => <li key={entry.text}><Choice title={entry.text} subtitle={entry.record} disabled={filling !== null} onClick={() => { found.current(entry.address); close('saved'); }} /></li>)}
          </ul>
        </div>
      </div>}
    </section>;
  }

  const none = text.length >= minChars && !streets.searching && streets.found.length === 0 && !filled;
  return <section ref={section} className="address-finder" aria-label={t('address_lookup.find.label')}>
    <TextField
      id={inputId}
      label={t('address_lookup.find.label')}
      placeholder={t('address_lookup.find.placeholder')}
      value={typed}
      maxLength={200}
      autoComplete="off"
      aria-busy={streets.searching || undefined}
      onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}
      onChange={event => { setTyped(event.target.value); retype(); }}
    />
    <Status key="status" id={filledId} danger={failed} count={streets.answered ? streets.found.length : 0}>{shownProblem ? t(shownProblem, {provider})
      : filled ? [t(filledMessage[filled], {provider}), ofStreet(streetPostcode)].filter(Boolean).join(' ')
        : streets.searching && streets.found.length === 0 ? t('address_lookup.find.searching')
          : none ? t('address_lookup.find.none') : ''}</Status>
    {list('street', streets.found)}
  </section>;
}

/** One address to pick: a button with its street and, under it, its town or the record that holds it. */
function Choice({title, subtitle, loading, disabled, onClick}: {title: string; subtitle: string; loading?: boolean; disabled: boolean; onClick: () => void}) {
  return <Button type="button" variant="quiet" className="address-finder__suggestion" loading={loading} disabled={disabled} onClick={onClick}>
    <span className="address-finder__title">{title}</span>
    {subtitle && <span className="address-finder__subtitle">{subtitle}</span>}
  </Button>;
}

/**
 * What the search came to, announced as it changes. It is always on the
 * page, the same one on both steps, as a live region must be before its
 * text is; how many suggestions there are is said to screen readers only,
 * who cannot see the list appear. With an `id` it can take the focus.
 */
function Status({id, danger, count, children}: {id?: string; danger: boolean; count: number; children: ReactNode}) {
  const t = useT();
  return <p id={id} tabIndex={id ? -1 : undefined} className={children ? 'address-finder__note' : 'sr-only'} data-tone={danger ? 'danger' : undefined} role="status">
    {children}
    {count > 0 && <span className="sr-only"> {t('address_lookup.find.count', {count})}</span>}
  </p>;
}
