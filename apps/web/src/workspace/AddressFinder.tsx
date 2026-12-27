import {createContext, useCallback, useContext, useEffect, useId, useRef, useState} from 'react';
import {Button, TextField} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {AddressLookupError, addressLookupProviders, notAvailable, type AddressLookupClient, type AddressLookupProblem, type AddressLookupState, type AddressSuggestion, type FoundAddress} from './addressLookup';
import type {AddressLookupPlatform} from './settings';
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

/**
 * Finds an address from the phone's maps, beside the fields the member can
 * always type in themselves: on a place step, and in every address input. It takes one box: no
 * question is asked, since lookup is on by default and the workspace's
 * setting turns it off (Settings → Address lookup).
 *
 * - What the member types in the box, and only that, is sent, after the
 *   shell's pause and at least its fewest characters. The list of
 *   suggestions says where they come from.
 * - Picking a suggestion asks for its parts and hands them to `onFound`,
 *   which fills the address in for the member to check and edit.
 * - Offline, nothing is offered and nothing is queued.
 */
export function AddressFinder({onFound}: {onFound: (address: FoundAddress) => void}) {
  const context = useContext(AddressLookupContext);
  const t = useT();
  const inputId = useId();
  const listId = useId();
  const [lookup, setLookup] = useState<AddressLookupState | null>(null);
  const [isOnline, setOnline] = useState(online);
  const [typed, setTyped] = useState('');
  const [suggestions, setSuggestions] = useState<AddressSuggestion[]>([]);
  const [searching, setSearching] = useState(false);
  const [problem, setProblem] = useState<AddressLookupProblem | null>(null);
  const [filling, setFilling] = useState<number | null>(null);
  const [filled, setFilled] = useState(false);
  const pending = useRef<AbortController | null>(null);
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
  const text = typed.trim();
  const minChars = lookup?.minChars ?? 3;
  useEffect(() => {
    if (!client || !on || !isOnline || text.length < minChars || problem === 'daily_limit' || problem === 'off') {
      setSuggestions([]);
      setSearching(false);
      return;
    }
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      setSearching(true);
      client.suggest(text, controller.signal).then(found => {
        if (controller.signal.aborted) return;
        setSuggestions(found);
        setProblem(null);
      }, (reason: unknown) => {
        if (controller.signal.aborted) return;
        const kind = reason instanceof AddressLookupError ? reason.problem : 'unavailable';
        // Typing faster than the shell allows: the next pause asks again.
        if (kind !== 'too_fast') setProblem(kind);
        setSuggestions([]);
      }).finally(() => { if (!controller.signal.aborted) setSearching(false); });
    }, lookup?.pauseMs ?? 300);
    return () => { window.clearTimeout(timer); controller.abort(); };
    // `problem` is left out: a failed lookup is not retried until the member types again.
  }, [client, on, isOnline, text, minChars, lookup?.pauseMs]);

  if (!context || !client || !lookup || !lookup.available || !isOnline) return null;
  if (!lookup.on) return null;
  const platform = context.platform ?? 'ios';
  const provider = lookup.provider ?? addressLookupProviders[platform]?.provider ?? '';

  const choose = async (suggestion: AddressSuggestion, position: number) => {
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    setFilling(position);
    setProblem(null);
    try {
      const place = await client.place(placeQuery(suggestion), controller.signal);
      if (controller.signal.aborted) return;
      if (!place) { setProblem('failed'); return; }
      found.current(place);
      setFilled(true);
      setSuggestions([]);
      setTyped('');
    } catch (reason) {
      if (controller.signal.aborted) return;
      setProblem(reason instanceof AddressLookupError && reason.problem !== 'too_fast' && reason.problem !== 'text_invalid' ? reason.problem : 'failed');
    } finally {
      if (!controller.signal.aborted) setFilling(null);
    }
  };

  const shownProblem = problem && problem !== 'too_fast' && problem !== 'text_invalid' ? problemMessage[problem] : null;
  return <section className="address-finder" aria-labelledby={inputId}>
    <TextField
      id={inputId}
      label={t('address_lookup.find.label')}
      placeholder={t('address_lookup.find.placeholder')}
      value={typed}
      maxLength={200}
      autoComplete="off"
      aria-controls={suggestions.length > 0 ? listId : undefined}
      aria-busy={searching || undefined}
      onChange={event => { setTyped(event.target.value); setFilled(false); if (problem !== 'daily_limit' && problem !== 'off') setProblem(null); }}
    />
    {shownProblem && <p className="address-finder__note" data-tone={problem === 'failed' || problem === 'unavailable' ? 'danger' : undefined} role="status">{t(shownProblem, {provider})}</p>}
    {filled && <p className="address-finder__note" role="status">{t('address_lookup.find.filled', {provider})}</p>}
    {suggestions.length > 0 && <div className="address-finder__results">
      <ul id={listId} className="address-finder__list" aria-label={t.accessibleName('address_lookup.find.suggestions', {provider})}>
        {suggestions.map((suggestion, position) => <li key={`${position}:${suggestion.title}:${suggestion.subtitle}`}>
          <Button type="button" variant="quiet" className="address-finder__suggestion" loading={filling === position} disabled={filling !== null} onClick={() => void choose(suggestion, position)}>
            <span className="address-finder__title">{suggestion.title}</span>
            {suggestion.subtitle && <span className="address-finder__subtitle">{suggestion.subtitle}</span>}
          </Button>
        </li>)}
      </ul>
      <p className="address-finder__source" aria-hidden="true">{t('address_lookup.find.suggestions', {provider})}</p>
    </div>}
    {text.length >= minChars && !searching && suggestions.length === 0 && !shownProblem && !filled && <p className="address-finder__note" role="status">{t('address_lookup.find.none')}</p>}
  </section>;
}
