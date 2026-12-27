import {createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode} from 'react';
import {Button, TextField} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {AddressLookupError, notAvailable, type AddressLookupClient, type AddressLookupProblem, type AddressLookupState, type AddressSuggestion, type FoundAddress} from './addressLookup';
import {addressOf, houseNumber, lacksNumber, MOST_NUMBER_CHARS, numberQuery, numberSuggestions, streetQuery, withNumber, type PickedStreet} from './houseNumber';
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
type Filled = 'maps' | 'typed' | 'saved';
const filledMessage: Record<Filled, MessageId> = {
  maps: 'address_lookup.find.filled',
  typed: 'address_lookup.number.filled',
  saved: 'address_lookup.saved.filled',
};

/** What is being filled in: a suggestion by its place in the list. */
type Filling = {step: 'street' | 'number'; position: number};

/**
 * Finds an address with the provider the shell names, beside the fields the member can
 * always type in themselves: on a place step, and in every address input. No
 * question is asked, since lookup is on by default and the workspace's
 * setting turns it off (Settings → Address lookup).
 *
 * - What the member types in the box, and only that, is sent, after the
 *   shell's pause and at least its fewest characters. The list of
 *   suggestions says where they come from. (The shell adds the workspace's
 *   country; the page neither sends nor knows it.)
 * - Picking a suggestion asks for its parts. One with a house number is
 *   handed to `onFound`, which fills the address in for the member to check
 *   and edit.
 * - One that is a street without a number keeps the finder open: the street
 *   stays, and the member types the number. Each number is suggested on
 *   that street as it is typed, one lookup for each pause. A provider that
 *   knows the street's numbers is asked for them first. The street's
 *   addresses saved in the workspace are offered below. The number can be
 *   used as typed, or left out, without asking the maps.
 * - Offline, no search is offered and nothing is queued. A street picked
 *   before that stays, with the number to use as typed.
 */
export function AddressFinder({onFound}: {onFound: (address: FoundAddress) => void}) {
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
  const pending = useRef<AbortController | null>(null);
  // Where focus goes once what the member used is gone from the page.
  const focusNext = useRef<string | null>(null);
  // The caller's latest `onFound`, so an answer that arrives after the member
  // typed elsewhere in the step fills the address into what they typed.
  const found = useRef(onFound);
  found.current = onFound;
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
  const mayAsk = on && isOnline && !stopped;
  const pauseMs = lookup?.pauseMs ?? 300;
  const minChars = lookup?.minChars ?? 3;
  const text = typed.trim();
  const number = houseNumber(typedNumber);
  const streets = useSuggestions({client, query: mayAsk && !street && text.length >= minChars ? text : null, pauseMs, onProblem: setProblem});
  // A provider that knows the street's numbers is asked for them before one is typed.
  const lists = lookup?.listsNumbers ?? false;
  const numberText = street && (lists && number === '' ? streetQuery(street.place) : numberQuery(street.place, number));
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
  if (!isOnline && !street) return null;
  const provider = lookup.provider ?? '';

  /** Fills an address in and goes back to an empty search box. */
  const fill = (address: FoundAddress, from: Filled) => {
    pending.current?.abort();
    setFilling(null);
    found.current(address);
    focusNext.current = filledId;
    setFilled(from);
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
    setFilling(at);
    setProblem(null);
    try {
      const place = await client.place(placeQuery(suggestion), controller.signal);
      if (controller.signal.aborted) return;
      if (!place) { setProblem('failed'); return; }
      if (!lacksNumber(place)) { fill(addressOf(place), 'maps'); return; }
      if (at.step === 'number') {
        // The very number typed was suggested, but the address leaves it out; or another was, and only its line says which.
        if (street && numberSuggestions([suggestion], street, number).exact.length > 0) fill(withNumber(place, number), 'typed');
        else fill({...addressOf(place), line1: suggestion.title, postcode: ''}, 'maps');
        return;
      }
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
  /** Back to the search box as it was: its suggestions are still there, and nothing is asked again. */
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
    const {shown, exact, here} = numberSuggestions(numbers.found, street, number);
    const offered = number === '' && !lists ? [] : shown;
    // The number as typed is offered once the maps have no better answer: not known there, or not to be asked.
    const unasked = !mayAsk || failed || numberQuery(street.place, number) === null;
    const asTyped = number !== '' && (unasked || (numbers.answered && exact.length === 0));
    const status = shownProblem ? t(shownProblem, {provider})
      : !isOnline ? t('address_lookup.number.offline')
        : numbers.searching && offered.length === 0 ? t('address_lookup.find.searching')
          : number !== '' && numbers.answered && here === 0 ? t('address_lookup.number.none', {provider, number}) : '';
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
        onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}
        onChange={event => { setTypedNumber(event.target.value); retype(); }}
      />
      <Status danger={failed} count={numbers.answered ? offered.length : 0}>{status}</Status>
      {list('number', offered)}
      <div className="address-finder__other">
        {asTyped && <Button type="button" variant="secondary" disabled={filling !== null} onClick={() => fill(withNumber(street.place, number), 'typed')}>{t('address_lookup.number.as_typed', {number})}</Button>}
        <Button type="button" variant="quiet" disabled={filling !== null} onClick={() => fill(addressOf(street.place), 'maps')}>{t('address_lookup.number.no_number')}</Button>
      </div>
      {saved.length > 0 && <div className="address-finder__saved">
        <p id={`${id}-saved`} className="address-finder__heading">{t('address_lookup.saved.title')}</p>
        <div className="address-finder__results">
          <ul className="address-finder__list" aria-labelledby={`${id}-saved`}>
            {saved.map(entry => <li key={entry.text}><Choice title={entry.text} subtitle={entry.record} disabled={filling !== null} onClick={() => fill(entry.address, 'saved')} /></li>)}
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
      onChange={event => { setTyped(event.target.value); retype(); }}
    />
    <Status danger={failed} count={streets.answered ? streets.found.length : 0}>{shownProblem ? t(shownProblem, {provider})
      : streets.searching && streets.found.length === 0 ? t('address_lookup.find.searching')
        : none ? t('address_lookup.find.none') : ''}</Status>
    {filled && <p id={filledId} tabIndex={-1} className="address-finder__note">{t(filledMessage[filled], {provider})}</p>}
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
 * page, as a live region must be before its text is; how many suggestions
 * there are is said to screen readers only, who cannot see the list appear.
 */
function Status({danger, count, children}: {danger: boolean; count: number; children: ReactNode}) {
  const t = useT();
  return <p className={children ? 'address-finder__note' : 'sr-only'} data-tone={danger ? 'danger' : undefined} role="status">
    {children}
    {count > 0 && <span className="sr-only"> {t('address_lookup.find.count', {count})}</span>}
  </p>;
}
