import {createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode} from 'react';
import {Button, TextField} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {AddressLookupError, notAvailable, type AddressLookupClient, type AddressLookupProblem, type AddressLookupState, type AddressSuggestion, type FoundAddress, type FoundPlace, type PlaceRow} from './addressLookup';
import {addressOf, askedPlace, doorOf, doorParts, houseNumber, isInDistrict, isListedPostcode, lacksNumber, listedStreet, MOST_NUMBER_CHARS, numberQuery, numberSuggestions, sameText, streetQuery, withNumber, type PickedStreet} from './houseNumber';
import {draftPart} from '../objects/address';
import {isTheirs, type Since} from '../objects/foundAddress';
import {placeOf, rowName, Trail, useRowLine, type Crumb} from './PlaceSteps';
import {SavedAddressesContext, type SavedAddress} from './savedAddresses';
import type {AddressLookupPlatform} from './settings';
import {usePlaceList, type ListQuestion} from './usePlaceList';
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
  no_list: 'address_lookup.steps.gone',
  list_changed: 'address_lookup.steps.changed',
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
type Filled = 'maps' | 'typed' | 'saved' | 'kept' | 'listed' | 'postcode' | 'twice';
const filledMessage: Record<Filled, MessageId> = {
  maps: 'address_lookup.find.filled',
  typed: 'address_lookup.number.filled',
  saved: 'address_lookup.saved.filled',
  kept: 'address_lookup.find.kept',
  listed: 'address_lookup.steps.filled_street',
  postcode: 'address_lookup.steps.filled',
  twice: 'address_lookup.steps.filled_twice',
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
 * Where the device has a list of places (ADR 0046 §4.5), a town typed in
 * the box is looked for there first, and its area and street are picked
 * from the list, which sends nothing. The maps are asked at once when the
 * list has no such town, and when the member taps "Search the maps"; a
 * list that could not be read is no reason. What they find goes on from the
 * step it is at: a town in the list's own country, when the list has one of
 * its name, or else the member picks which. A postcode the member looked for
 * stays for a street that can have it. A street of the list stays the list's:
 * of the maps' answer for its number only a postcode is taken, and only when it
 * is of that number and can be that street's. Where the list cannot tell two
 * streets apart, the maps are not asked and the postcode is the member's to
 * type. The list is there with lookup turned off and offline too. The page goes
 * by the steps and words the shell gives, and knows neither the country nor
 * whose list it is.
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
  const [inputId, numberId, streetId, filledId, trailId] = [id, `${id}-number`, `${id}-street`, `${id}-filled`, `${id}-trail`];
  const section = useRef<HTMLElement>(null);
  const [lookup, setLookup] = useState<AddressLookupState | null>(null);
  const [isOnline, setOnline] = useState(online);
  const [typed, setTyped] = useState('');
  const [street, setStreet] = useState<PickedStreet | null>(null);
  const [typedNumber, setTypedNumber] = useState('');
  // The places picked from the list on the way to a street, and what shortens the list of the step now.
  const [trail, setTrail] = useState<Crumb[]>([]);
  const [startedAt, setStartedAt] = useState('');
  const [filter, setFilter] = useState('');
  // The text the member asked the maps for, though there is a list.
  const [asked, setAsked] = useState<string | null>(null);
  // The town the maps named, where the list has several of its name or could not be read to its end; and the postcode the member looked for, whose street is still to be picked.
  const [several, setSeveral] = useState<{place: string; all: boolean} | null>(null);
  const [carried, setCarried] = useState('');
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
  const lists = lookup?.lists;
  const crumb = trail.at(-1);
  // What is looked for in this step: in the box, or in the field that shortens the list.
  const wanted = crumb ? filter.trim() : text;
  const firstStep = lists?.steps[0];
  const question: ListQuestion | null = !lists || !firstStep || street ? null
    : crumb ? {step: crumb.step, under: crumb.id, text: wanted}
      : text.length >= lists.minChars ? {step: firstStep, text} : null;
  const places = usePlaceList({client, question, onChanged: () => { setTrail([]); setFilter(''); setProblem('list_changed'); focusNext.current = inputId; },
    // In the first step the maps go on by themselves; further on, the places picked are gone, and the town typed before is not sent for that.
    onGone: () => { if (crumb) { setProblem('no_list'); setTyped(''); focusNext.current = inputId; } setTrail([]); setFilter(''); read(); }});
  const [firstCrumb] = trail;
  const town = firstCrumb?.name ?? '';
  // The town as the maps are told of it: with where it is, when its name is not the only one.
  const whichTown = firstCrumb ? placeOf(firstCrumb) : '';
  const none = places.answered && places.total === 0;
  // The list answers first: what is in it is not sent unless the member asks for it.
  const byMaps = asked === wanted || (!crumb && (!lists || !question || none));
  const mapsText = crumb ? `${wanted}, ${whichTown}`.slice(0, MOST_PLACE_CHARS).trim() : text;
  const streets = useSuggestions({client, query: mayAsk && !street && byMaps && wanted.length >= minChars ? mapsText : null, pauseMs, onProblem: setProblem});
  // A provider that knows the street's numbers is asked for them before one is typed; not for a street of the list, which nobody was told of.
  const listsNumbers = lookup?.listsNumbers ?? false;
  // Only a postcode is wanted for a listed street, and one that may be another's is not.
  const numberText = !street || street.listed?.twice ? null : listsNumbers && !street.listed && number === '' ? streetQuery(street.place) : numberQuery(askedPlace(street), door.number);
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
  }, [street, filled, trail, asked, places.rows.length, places.failed]);

  const rowLine = useRowLine(!crumb);
  if (!context || !client || !lookup || (!on && !lists)) return null;
  if (!reachable && !street && !lists) return null;
  const provider = lookup.provider ?? '';

  /** Hands an address over, unless the first line is the member's since; says whether it did. */
  const hand = (address: FoundAddress, since: Since) => {
    if (isTheirs(latest.current, 'line1', since)) return false;
    found.current(address, since);
    return true;
  };
  /** Fills in the number typed for the street in hand. */
  const refine = (address: FoundAddress) => last !== null && hand(address, {filled: last});
  /** The street in hand with a number, and its postcode where that is what the member picked. */
  const numbered = (picked: PickedStreet, said: string): FoundAddress => ({...withNumber(picked.place, said), ...(picked.ofPostcode && {postcode: picked.place.postcode})});
  /** Goes back to an empty search box, and says what was filled in. */
  const close = (from: Filled, postcode = '') => {
    pending.current?.abort();
    setFilling(null);
    setLast(null);
    focusNext.current = filledId;
    setFilled(from);
    setStreetPostcode(postcode);
    setStreet(null);
    setTrail([]);
    setFilter('');
    setAsked(null);
    setSeveral(null);
    setCarried('');
    setTyped('');
    setTypedNumber('');
    streets.clear();
    numbers.clear();
  };
  /** The street the member picked, filled in at once for its number to refine. */
  const take = (picked: PickedStreet, held: unknown) => {
    setLast(hand(addressOf(picked.place), {held}) ? addressOf(picked.place) : null);
    setFilled(null);
    focusNext.current = numberId;
    setTypedNumber('');
    setStreet(picked);
  };
  /** Goes to a step of the list: the one the last of `next` leads to, or the search box. */
  const step = (next: Crumb[], text = '') => {
    pending.current?.abort();
    setFilling(null);
    if (!stopped) setProblem(null);
    setFilled(null);
    setAsked(null);
    setFilter(text);
    setSeveral(null);
    if (next.length === 0) setCarried('');
    focusNext.current = next.length > 0 ? trailId : inputId;
    setTrail(next);
  };
  /** All of the town in hand, whatever the area. */
  const wholeTown = (text = '') => {
    if (firstCrumb) step([firstCrumb, ...(firstCrumb.step === 'street' ? [] : [{...firstCrumb, step: 'street' as const, whole: true}])], text);
  };
  const crumbOf = (row: PlaceRow & {place: null}): Crumb => ({name: row.title, ...(row.shared && {line: row.line}), ...row.leads});
  const pick = (row: PlaceRow) => {
    if (row.place) {
      const picked = listedStreet(row.place);
      const own = isInDistrict(carried, picked);
      take(own ? {...picked, place: {...picked.place, postcode: carried}, ofPostcode: true} : picked, latest.current);
      return;
    }
    // A place around the one typed is under it, as the list writes it; any other was found by its own name.
    if (!crumb) setStartedAt(row.around ? places.rows.find(({title}) => sameText(title, text))?.title ?? text : '');
    step([...trail, crumbOf(row)]);
  };
  /** Every town of that very name in the list; not `all` when it could not be read to its end. */
  const townsNamed = async (name: string, signal: AbortSignal) => {
    const named: (PlaceRow & {place: null})[] = [];
    if (!firstStep) return {named, all: true};
    for (let skip = 0; ;) {
      const page = await client.list({step: firstStep, text: name, skip}, signal).catch(() => null);
      if (!page) return {named, all: false};
      const {rows, total} = page;
      for (const row of rows) if (!row.place && (sameText(row.title, name) || sameText(row.other, name))) named.push(row);
      skip += rows.length;
      if (rows.length === 0 || skip >= total) return {named, all: true};
    }
  };
  /** The maps named a town and no street: goes on from it where the list has it, and says whether it did. */
  const goneOn = async (place: FoundPlace, title: string, held: unknown, signal: AbortSignal): Promise<boolean> => {
    const {line1, street: road, locality, postcode} = place;
    if (!lists || place.country !== lists.country || road !== '' || locality === '' || (line1 !== '' && !sameText(line1, locality) && !sameText(line1, postcode))) return false;
    const inHand = crumb !== undefined && sameText(locality, town);
    const {named, all} = inHand ? {named: [], all: true} : await townsNamed(locality, signal);
    const [row] = named;
    if (signal.aborted || (!inHand && !row && all)) return false;
    // The postcode of any other place is that of its middle.
    const own = postcode !== '' && sameText(title, postcode);
    if (own) hand({...addressOf(place), line1: ''}, {held});
    if (inHand) wholeTown();
    else if (row && named.length === 1 && all) { setStartedAt(''); step([crumbOf(row)]); }
    // Which one the maps meant is not to be guessed.
    else { step([]); setTyped(locality); setSeveral({place: locality, all}); }
    setCarried(own ? postcode : '');
    return true;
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
      if (at.step === 'number' && street?.listed) {
        const sure = street.ofPostcode !== true && isListedPostcode(place, street, door.number);
        fill({...numbered(street, number), ...(sure && {postcode: place.postcode})}, street.ofPostcode ? 'maps' : sure ? 'postcode' : 'typed', last);
        return;
      }
      if (at.step === 'number' && street) {
        // The town alone says nothing of the street and number in hand.
        if (!place.street) fill({...numbered(street, number), line1: numberSuggestions([suggestion], street, door.number).exact.length > 0 ? numbered(street, number).line1 : suggestion.title}, 'typed', last);
        // The number typed was suggested, but the address leaves it out; or another was, and only its line says which.
        else if (!lacksNumber(place)) fill({...addressOf(place), ...doorParts(door)}, 'maps', last);
        else if (numberSuggestions([suggestion], street, door.number).exact.length > 0) fill(withNumber(place, number), 'typed', last);
        else fill({...addressOf(place), line1: suggestion.title, postcode: '', ...doorParts(door)}, 'maps', last);
        return;
      }
      if (await goneOn(place, suggestion.title, held, controller.signal)) return;
      if (controller.signal.aborted) return;
      if (!lacksNumber(place)) { fill(addressOf(place), 'maps'); return; }
      setCarried('');
      take({place, title: suggestion.title, ofPostcode: sameText(suggestion.title, place.postcode)}, held);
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
    focusNext.current = crumb ? trailId : inputId;
    setStreet(null);
    setTypedNumber('');
    numbers.clear();
  };
  const retype = () => { setFilled(null); setAsked(null); if (!stopped) setProblem(null); };

  const shownProblem = problem && problem !== 'too_fast' && problem !== 'text_invalid' ? problemMessage[problem] : null;
  const shownTrail = trail.length > 0 && <Trail id={trailId} start={startedAt || t('address_lookup.steps.search')} crumbs={trail} disabled={filling !== null} onBack={kept => { setStreet(null); setTypedNumber(''); numbers.clear(); step(trail.slice(0, kept)); }} />;
  // Said while the draft still holds it: a number may be added in the first line too.
  const ofStreet = (postcode: string) => postcode !== '' && draftPart(draft, 'postcode') === postcode && t('address_lookup.number.street_postcode');
  const failed = problem === 'failed' || problem === 'unavailable';
  const list = (step: Filling['step'], suggestions: AddressSuggestion[]) => suggestions.length > 0 && <div className="address-finder__results">
    <ul className="address-finder__list" aria-label={t.accessibleName('address_lookup.find.suggestions', {provider})}>
      {suggestions.map((suggestion, position) => <li key={`${position}:${suggestion.title}:${suggestion.subtitle}`}>
        <Choice title={suggestion.title} subtitle={suggestion.subtitle} loading={filling?.step === step && filling.position === position} disabled={filling !== null} onClick={() => void choose(suggestion, {step, position})} />
      </li>)}
    </ul>
    <p className="address-finder__source" aria-hidden="true">{t(street?.listed ? 'address_lookup.steps.postcode_from' : 'address_lookup.find.suggestions', {provider})}</p>
  </div>;

  if (street) {
    const suggested = numberSuggestions(numbers.found, street, door.number);
    // The maps may write a listed street with another town, and only this number's postcode is wanted.
    const {shown, exact, here} = !street.listed ? suggested : (({exact}) => ({shown: exact, exact, here: exact.length}))(
      suggested.exact.length > 0 ? suggested : numberSuggestions(numbers.found, {...street, place: {...street.place, locality: ''}}, door.number));
    const offered = number === '' && (!listsNumbers || street.listed) ? [] : shown;
    // The number as typed is offered once the maps have no better answer: not known there, or not to be asked.
    const unasked = !mayAsk || failed || numberText === null;
    const asTyped = number !== '' && (unasked || (numbers.answered && exact.length === 0));
    // Asked with no country, the maps may know the number and not have been asked well.
    const unknown: MessageId = lookup.countryUsed ? 'address_lookup.number.none' : 'address_lookup.number.none_no_country';
    const searching = numbers.searching && offered.length === 0;
    const status = shownProblem ? t(shownProblem, {provider})
      : !reachable ? t('address_lookup.number.offline')
        : searching ? t('address_lookup.find.searching')
          : number !== '' && numbers.answered && here === 0 ? t(unknown, {provider, number: door.number}) : '';
    const theirs = last === null || isTheirs(draft, 'line1', {filled: last});
    const ownPostcode = street.ofPostcode === true;
    // Another street may be meant by the same words, so no postcode is to be had here.
    const twice = street.listed?.twice === true && !ownPostcode;
    const settled = !ownPostcode && number !== '' && (unasked || numbers.answered);
    const only = numbers.answered && exact.length === 1 ? exact[0] : undefined;
    return <section ref={section} className="address-finder" aria-label={t('address_lookup.find.label')}>
      {shownTrail}
      <div className="address-finder__street">
        <p id={streetId}>
          <span className="address-finder__title">{street.place.street}</span>
          {street.place.locality && <span className="address-finder__subtitle">{[street.place.locality, street.listed && street.place.region].filter(Boolean).join(', ')}</span>}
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
            const address = next === '' ? addressOf(street.place) : numbered(street, next);
            if (refine(address)) setLast(address);
          }
          retype();
        }}
      />
      {street.listed && !street.listed.twice && mayAsk && <p className="address-finder__note">{t('address_lookup.steps.check_number')}</p>}
      <Status key="status" danger={failed} said={numbers.answered && offered.length > 0 ? t('address_lookup.find.count', {count: offered.length}) : ''}>{[status, theirs ? t('address_lookup.find.kept') : settled && t(twice ? 'address_lookup.steps.filled_twice' : 'address_lookup.number.filled'), !ownPostcode && ofStreet(street.place.postcode)].filter(Boolean).join(' ')}</Status>
      {list('number', offered)}
      <div className="address-finder__other">
        {asTyped && <Button type="button" variant="secondary" disabled={filling !== null} onClick={() => close(refine(numbered(street, number)) ? ownPostcode ? 'maps' : twice ? 'twice' : 'typed' : 'kept')}>{t('address_lookup.number.as_typed', {number})}</Button>}
        <Button type="button" variant="quiet" disabled={filling !== null} onClick={() => close(refine(addressOf(street.place)) ? twice ? 'twice' : street.listed && !ownPostcode ? 'listed' : 'maps' : 'kept', ownPostcode ? '' : street.place.postcode)}>{t('address_lookup.number.no_number')}</Button>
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

  const suggesting = byMaps && mayAsk && wanted.length >= minChars;
  const listed = question !== null && asked !== wanted;
  const missing = listed && none && wanted !== '';
  const offersMaps = mayAsk && listed && !suggesting && wanted.length >= minChars && (places.failed || (crumb ? none : places.rows.length > 0));
  const nowhere = suggesting && !streets.searching && streets.found.length === 0 && !filled;
  const status = shownProblem ? t(shownProblem, {provider})
    : places.failed && !suggesting ? t('address_lookup.steps.failed')
      : filled ? [t(filledMessage[filled], {provider}), ofStreet(streetPostcode)].filter(Boolean).join(' ')
        : suggesting ? (streets.searching && streets.found.length === 0 ? t('address_lookup.find.searching') : nowhere ? t('address_lookup.find.none') : '')
          : missing ? t(crumb ? 'address_lookup.steps.none' : on && !reachable ? 'address_lookup.steps.none_offline' : 'address_lookup.steps.none_first', {text: wanted})
            : places.searching && places.rows.length === 0 ? t('address_lookup.steps.loading')
              : listed || crumb ? [several && t(several.all ? 'address_lookup.steps.several' : 'address_lookup.steps.not_all', {place: several.place}), carried && t('address_lookup.steps.postcode_kept', {postcode: carried})].filter(Boolean).join(' ') : '';
  const said = suggesting ? (streets.answered && streets.found.length > 0 ? t('address_lookup.find.count', {count: streets.found.length}) : '')
    : listed && places.answered && places.total > 0 ? t('address_lookup.steps.count', {total: places.total}) : '';
  const inArea = crumb?.step === 'street' && firstCrumb?.step !== 'street' && !crumb.whole;
  const searchMaps = () => { focusNext.current = filledId; setAsked(wanted); };
  return <section ref={section} className="address-finder" aria-label={t('address_lookup.find.label')}>
    {shownTrail}
    <TextField
      key={crumb ? 'filter' : 'find'}
      id={inputId}
      label={crumb ? t(crumb.step === 'area' ? 'address_lookup.steps.area' : 'address_lookup.steps.street', {place: crumb.name}) : t('address_lookup.find.label')}
      placeholder={t(crumb ? 'address_lookup.steps.shorten' : lists ? 'address_lookup.steps.placeholder' : 'address_lookup.find.placeholder')}
      value={crumb ? filter : typed}
      maxLength={crumb ? 100 : 200}
      autoComplete="off"
      aria-busy={streets.searching || places.searching || undefined}
      onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}
      onChange={event => {
        const now = event.target.value;
        (crumb ? setFilter : setTyped)(now);
        // An answer still on its way was for another text.
        pending.current?.abort();
        setFilling(null);
        // Another town is looked for: the postcode was not of it.
        if (!crumb && !(several && now.toLowerCase().startsWith(several.place.toLowerCase()))) { setSeveral(null); setCarried(''); }
        retype();
      }}
    />
    <Status key="status" id={filledId} danger={failed || (places.failed && !suggesting)} said={said}>{status}</Status>
    {places.failed && !suggesting && <Button type="button" variant="secondary" onClick={() => { focusNext.current = filledId; places.retry(); }}>{t('common.try_again')}</Button>}
    {suggesting ? list('street', streets.found) : listed && lists && (places.rows.length > 0 || offersMaps) && <div className="address-finder__results">
      <ul className="address-finder__list" aria-label={t(crumb ? crumb.step === 'area' ? 'address_lookup.steps.area' : 'address_lookup.steps.street' : 'address_lookup.steps.town', {place: crumb?.name ?? ''})}>
        {crumb?.step === 'area' && wanted === '' && places.rows.length > 0 && <li><Choice title={t('address_lookup.steps.all_of', {place: crumb.name})} subtitle={t('address_lookup.steps.unsure')} leads disabled={filling !== null} onClick={() => wholeTown()} /></li>}
        {places.rows.map((row, position) => <li key={`${position}:${row.leads?.id ?? row.title}`}>
          <Choice id={`${id}-row-${position}`} title={rowName(row)} subtitle={rowLine(row)} leads disabled={filling !== null} onClick={() => pick(row)} />
        </li>)}
        {offersMaps && <li><Choice title={t(crumb ? 'address_lookup.steps.maps_in' : 'address_lookup.steps.maps', {text: wanted, place: whichTown})} subtitle={t('address_lookup.steps.maps_sent', {provider})} disabled={filling !== null} onClick={searchMaps} /></li>}
      </ul>
      {places.rows.length > 0 && <p className="address-finder__source">{t('address_lookup.steps.credit', {source: lists.credit})}</p>}
    </div>}
    {listed && places.answered && places.rows.length > 0 && places.rows.length < places.total && <Button type="button" variant="secondary" loading={places.searching} onClick={() => { focusNext.current = `${id}-row-${places.rows.length}`; void places.more(); }}>{t('address_lookup.steps.more', {shown: places.rows.length, total: places.total})}</Button>}
    {crumb && listed && firstCrumb && (inArea || (crumb.step === 'area' && none)) && <div className="address-finder__other">
      <Button type="button" variant="quiet" disabled={filling !== null} onClick={() => wholeTown(filter)}>{t('address_lookup.steps.not_here', {place: firstCrumb.name})}</Button>
    </div>}
  </section>;
}

/** One address to pick: a button with its street and, under it, its town or the record that holds it. */
function Choice({id, title, subtitle, leads, loading, disabled, onClick}: {id?: string; title: string; subtitle: string; leads?: boolean; loading?: boolean; disabled: boolean; onClick: () => void}) {
  return <Button id={id} type="button" data-leads={leads || undefined} variant="quiet" className="address-finder__suggestion" loading={loading} disabled={disabled} onClick={onClick}>
    <span className="address-finder__title">{title}</span>
    {subtitle && <span className="address-finder__subtitle">{subtitle}</span>}
  </Button>;
}

/**
 * What the search came to, announced as it changes. It is always on the
 * page, the same one on both steps, as a live region must be before its
 * text is; how many there are to pick (`said`) is for screen readers only,
 * who cannot see the list appear. With an `id` it can take the focus.
 */
function Status({id, danger, said, children}: {id?: string; danger: boolean; said: string; children: ReactNode}) {
  return <p id={id} tabIndex={id ? -1 : undefined} className={children ? 'address-finder__note' : 'sr-only'} data-tone={danger ? 'danger' : undefined} role="status">
    {children}
    {said && <span className="sr-only"> {said}</span>}
  </p>;
}
