import React, {useContext, useEffect, useId, useMemo, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {CaretLeft, Check, MapTrifold, Minus, NavigationArrow} from '@phosphor-icons/react';
import {Button} from '../components/ui';
import {MAX_PIN_DETAIL, type DeviceMapClient, type MapMissing, type MapPin, type MapUnread, type PinLook} from '../device/map';
import {useT, type MessageId} from '../i18n';
import {addressLines, isMaskedValue, mapsDirectionsUrl, readAddress} from '../objects/address';
import {optionOutcome, type ObjectDescription} from '../objects/api';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {addressLookupProviders} from '../workspace/addressLookup';
import type {CardMap} from './api';
import {formatCardValue, type ShownRecord} from './format';
import {useDeviceMap} from './useDeviceMap';

/** One record as the list and its pin show it. */
export type Stop = {
  record: ShownRecord;
  /** Its place in the order of the day, from 1: the number on its pin. */
  number: number;
  look: PinLook;
  /** How far along it is, in the object's own words; empty when it says nothing. */
  status: string;
};

/**
 * The records in the card's order, each with how it looks: by the outcome
 * the object's status field declares for its value (ADR 0037 §1), the first
 * one still open being the next. Without the field's description nothing is
 * known to be finished or next, and none is said to be.
 */
export function stopsOf(records: readonly ShownRecord[], map: CardMap, description: ObjectDescription | null): Stop[] {
  const field = description?.fields.find(candidate => candidate.apiName === map.status);
  let next = false;
  return records.map((record, index) => {
    const value = record.map?.status;
    const option = field?.options.find(candidate => candidate.value === value);
    const outcome = option ? optionOutcome(option) : undefined;
    let look: PinLook = outcome === 'positive' ? 'finished' : outcome === 'negative' ? 'stopped' : 'other';
    if (outcome === 'open' && !next) {
      next = true;
      look = 'next';
    }
    return {record, number: index + 1, look, status: field ? formatCardValue(map.status, value, field) : ''};
  });
}

/** An object's name inside a sentence: "Visits" as "visits", while "SLAs" stays as it is. */
export function insideSentence(label: string): string {
  const [first = '', ...rest] = [...label];
  const tail = rest.join('');
  return tail === tail.toLowerCase() ? first.toLowerCase() + tail : label;
}

const clip = (text: string, most: number) => [...text].slice(0, most).join('');

const failures = {
  locked: 'today.map.locked',
  not_available: 'today.map.unavailable',
  failed: 'today.map.failed',
} as const satisfies Record<Exclude<MapUnread, 'loading'>, MessageId>;

/** What a record without a pin says of its address. */
const missingMessages = {
  looking: 'today.map.looking',
  not_found: 'today.map.not_found',
  waiting: 'today.map.waiting',
  off: 'today.map.waiting',
  undecided: 'today.map.waiting',
} as const satisfies Record<MapMissing, MessageId>;

const focusable = 'a[href], button:not([disabled])';

function useOnline(): boolean {
  const [online, setOnline] = useState(() => navigator.onLine !== false);
  useEffect(() => {
    const read = () => setOnline(navigator.onLine !== false);
    window.addEventListener('online', read);
    window.addEventListener('offline', read);
    return () => {
      window.removeEventListener('online', read);
      window.removeEventListener('offline', read);
    };
  }, []);
  return online;
}

/**
 * A card's records on the phone's own map (ADR 0041 §10), over the whole
 * screen: the header, a rectangle the phone draws its map in, and below it
 * the list or, for a chosen record, its details. The map is a native view
 * above the page, so nothing of the page is put over it; whatever the map
 * offers, the list offers too.
 */
export function TodayMap({client, map, records, locked, describe, onNavigate, onChanged, onClose}: {
  client: DeviceMapClient;
  map: CardMap;
  records: readonly ShownRecord[];
  /** The phone's files are locked: nothing of the records may be seen until the card has been read again. */
  locked: boolean;
  describe: (object: string) => Promise<ObjectDescription | null>;
  onNavigate: (route: string) => void;
  /** The records changed on the phone: the card reads them again. */
  onChanged: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const online = useOnline();
  const titleId = useId();
  const layerRef = useRef<HTMLDivElement>(null);
  const slotRef = useRef<HTMLDivElement>(null);
  const detailRef = useRef<HTMLHeadingElement>(null);
  const [description, setDescription] = useState<ObjectDescription | null | undefined>();
  const [chosen, setChosen] = useState<string | null>(null);
  /** The row to go back to from the details. */
  const [returnTo, setReturnTo] = useState<string | null>(null);
  useEffect(() => {
    let current = true;
    void describe(map.object).then(found => { if (current) setDescription(found); });
    return () => { current = false; };
  }, [describe, map.object]);

  const stops = useMemo(() => stopsOf(records, map, description ?? null), [records, map, description]);
  const time = (value: unknown) => {
    const at = typeof value === 'string' ? new Date(value) : null;
    return at && !Number.isNaN(at.getTime()) ? t.intl.formatTime(at, {hour: '2-digit', minute: '2-digit'}) : '';
  };
  const period = ({record}: Stop) => [time(record.map?.starts), time(record.map?.ends)].filter(Boolean).join(' \u2013 ');
  const said = (stop: Stop) => stop.look === 'next' ? t('today.map.next') : stop.status;
  const approximate = t('today.map.approximate');
  const pins: MapPin[] | null = description === undefined ? null
    : stops.map(stop => ({record: stop.record.id, look: stop.look, detail: clip([time(stop.record.map?.starts), said(stop)].filter(Boolean).join(', '), MAX_PIN_DETAIL)}));
  // A chosen record that left the list has no details to show, nor again if it comes back.
  const stop = stops.find(candidate => candidate.record.id === chosen);
  const left = chosen !== null && !stop;
  useEffect(() => { if (left) setChosen(null); }, [left]);
  const choose = (record: string) => { setChosen(record); setReturnTo(record); };
  const {state, position, showPosition, retry, lookAgain} = useDeviceMap(client, {
    object: map.object, address: map.address, pins, approximate, selected: stop?.record.id ?? null, hidden: locked, slot: slotRef, onTapped: choose, onChanged,
  });

  // The details take focus when a record is chosen, and its row gets it back.
  const stopId = stop?.record.id;
  useEffect(() => {
    if (stopId !== undefined) { detailRef.current?.focus(); return; }
    if (returnTo === null) return;
    const rows = Array.from(layerRef.current?.querySelectorAll<HTMLElement>('[data-stop]') ?? []);
    (rows.find(row => row.dataset.stop === returnTo) ?? layerRef.current)?.focus();
    setReturnTo(null);
  }, [stopId, returnTo]);

  const latest = useRef({onClose, onChanged, back: () => undefined as void});
  latest.current = {onClose, onChanged, back: () => { if (stop) setChosen(null); else onClose(); }};
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const layer = layerRef.current;
    layer?.focus();
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const onKey = (event: KeyboardEvent) => {
      const at = document.activeElement;
      // A dialog over the map has the keys.
      if (!layer || (at !== document.body && at !== null && !layer.contains(at))) return;
      if (event.key === 'Escape') { event.preventDefault(); latest.current.back(); return; }
      if (event.key !== 'Tab') return;
      const items = Array.from(layer.querySelectorAll<HTMLElement>(focusable));
      const head = items[0];
      const tail = items[items.length - 1];
      if (!head || !tail) { event.preventDefault(); return; }
      if (!layer.contains(at)) { event.preventDefault(); (event.shiftKey ? tail : head).focus(); }
      else if (event.shiftKey && (at === head || at === layer)) { event.preventDefault(); tail.focus(); }
      else if (!event.shiftKey && at === tail) { event.preventDefault(); head.focus(); }
    };
    // Back after a while, perhaps on another day: the card is read again.
    const onShown = () => { if (document.visibilityState === 'visible') latest.current.onChanged(); };
    document.addEventListener('keydown', onKey);
    document.addEventListener('visibilitychange', onShown);
    return () => {
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('visibilitychange', onShown);
      document.body.style.overflow = previousOverflow;
      if (opener?.isConnected) opener.focus();
    };
  }, []);

  const ready = state.status === 'ready' ? state : undefined;
  const placed = ready ? stops.filter(({record}) => ready.placed.has(record.id)).length : 0;
  /** Why the listed records without a pin have none, as far as the phone looks addresses up. */
  const why = new Set(ready ? stops.flatMap(({record}) => ready.missing.get(record.id) ?? []) : []);
  /** Asked for with a button that goes with its line: focus stays in the map, unless it is elsewhere by now. */
  const lookNow = () => {
    const at = document.activeElement;
    if (at === null || at === document.body || at.closest('.today-map__lookup')) layerRef.current?.focus();
    lookAgain();
  };
  // Back online: what could not be looked up is tried again, once.
  const wasOnline = useRef(online);
  const waits = why.has('waiting');
  useEffect(() => {
    if (online && !wasOnline.current && waits) lookAgain();
    wasOnline.current = online;
  }, [online, waits, lookAgain]);
  /** Not every record listed is one the phone has read: the count waits. */
  const counted = ready && stops.every(({record}) => ready.placed.has(record.id) || ready.unplaced.has(record.id));
  /** Locked, the names go with the pins, and stay away until the records have been read again. */
  const hidden = locked || state.locked;
  const count = {on: t.intl.formatNumber(placed), total: t.intl.formatNumber(stops.length)};
  const plural = description?.pluralLabel;
  /** What is said where the address goes: a record that has no pin says why. */
  const place = ({record}: Stop) => {
    if (isMaskedValue(record.address)) return {text: t('today.map.hidden_address'), missing: true};
    const address = readAddress(record.address);
    if (!address) return {text: t('today.map.no_address'), missing: true};
    if (ready?.unplaced.has(record.id)) {
      const reason = ready.missing.get(record.id);
      return {text: t(reason ? missingMessages[reason] : 'today.map.no_position'), missing: true};
    }
    const line = addressLines(address)[0] ?? '';
    return ready?.approximate.has(record.id) ? {text: [line, approximate].filter(Boolean).join(' \u00b7 '), missing: false, note: t('today.map.approximate_alone')} : {text: line, missing: false};
  };
  const badge = (stop: Stop, missing: boolean) => <span className={`today-map__badge today-map__badge--${missing ? 'missing' : stop.look}`} aria-hidden="true">
    {!missing && stop.look === 'finished' ? <Check weight="bold" /> : !missing && stop.look === 'stopped' ? <Minus weight="bold" /> : t.intl.formatNumber(stop.number)}
  </span>;

  const lookup = why.has('off') || why.has('undecided') ? <LookupOff onTurnedOn={lookNow} />
    : waits ? <div className="today-map__lookup"><p role="status">{t('today.map.lookup_waiting')}</p>
      {online && <Button size="small" variant="secondary" onClick={lookNow}>{t('common.try_again')}</Button>}</div> : null;

  return createPortal(<div ref={layerRef} className="today-map" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}
    // Its events also reach the card it was opened from, whose long press starts arranging.
    onPointerDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()} onContextMenu={event => event.stopPropagation()}>
    <header className="today-map__header">
      <Button size="small" variant="quiet" className="today-map__back" onClick={onClose}><CaretLeft aria-hidden="true" />{t('today.map.back')}</Button>
      <h2 id={titleId} className="today-map__title">{t('today.map.title')}</h2>
      {ready && !locked && placed > 0 && <Button size="small" variant="secondary" className="today-map__me" aria-busy={position.note === 'asking' || position.note === 'hiding' || undefined} disabled={position.note === 'asking'} onClick={() => showPosition(!position.shown)}>
        {t(position.note === 'asking' ? 'today.map.asking_me' : position.shown ? 'today.map.hide_me' : 'today.map.show_me')}
      </Button>}
    </header>
    <div className="today-map__notices" role="status">
      {!online ? <p className="today-map__notice">{t('today.map.offline')}</p>
        : ready?.pictureMissing && placed > 0 ? <p className="today-map__notice">{t('today.map.picture_missing')}</p> : null}
      {position.note === 'denied' && <p className="today-map__notice">{t('today.map.position_denied')}</p>}
      {position.note === 'failed' && <p className="today-map__notice">{t('today.map.position_failed')}</p>}
      {position.note === 'still_shown' && <p className="today-map__notice">{t('today.map.position_hide_failed')}</p>}
      {position.shown && position.note === null && <span className="sr-only">{t('today.map.position_shown')}</span>}
    </div>
    <div ref={slotRef} className="today-map__slot">
      {locked && <div className="today-map__message">
        <p role="alert">{t('today.card.failed')}</p>
        <Button size="small" variant="secondary" onClick={onChanged}>{t('common.try_again')}</Button>
      </div>}
      {!locked && state.status === 'loading' && <div className="today-map__message" role="status"><p>{t('today.map.loading')}</p></div>}
      {!locked && state.status === 'error' && <div className="today-map__message">
        <p role="alert">{t(hidden && state.reason === 'failed' ? 'today.card.failed' : failures[state.reason])}</p>
        <Button size="small" variant="secondary" onClick={retry}>{t('common.try_again')}</Button>
      </div>}
      {!locked && counted && placed === 0 && stops.length > 0 && <div className="today-map__message"><MapTrifold aria-hidden="true" />{why.has('looking') ? <p role="status">{t('today.map.looking_all')}</p> : lookup ?? <p>{t('today.map.none_placed')}</p>}</div>}
    </div>
    <div className="today-map__sheet">
      {hidden ? null : stop ? <StopDetails stop={stop} heading={detailRef} line={[t.intl.formatNumber(stop.number), period(stop), said(stop)].filter(Boolean).join(' \u00b7 ')}
        note={place(stop)} object={description?.label} onBack={() => setChosen(null)} onNavigate={onNavigate} />
        : stops.length === 0 ? <p className="today-map__empty">{t('today.card.empty_list')}</p>
          : <>
            {counted && placed > 0 && lookup}
            {ready && <p className="today-map__count">{!counted ? t('today.map.loading') : plural ? t('today.map.count', {...count, objects: insideSentence(plural)}) : t('today.map.count_plain', count)}</p>}
            <ol className="today-map__list" aria-label={t('today.map.list')}>
              {stops.map(item => {
                const where = place(item);
                return <li key={item.record.id}><button type="button" className={`today-map__row today-map__row--${item.look}`} data-stop={item.record.id} onClick={() => choose(item.record.id)}>
                  {badge(item, where.missing)}
                  <span className="sr-only">{t.intl.formatNumber(item.number)}</span>
                  <span className="today-map__time">{time(item.record.map?.starts)}</span>
                  <span className="today-map__what"><span className="today-map__name">{item.record.name || t('today.card.unnamed')}</span><span className="today-map__where">{where.text}</span></span>
                  <span className="today-map__status">{said(item)}</span>
                </button></li>;
              })}
            </ol>
          </>}
    </div>
  </div>, document.body);
}

/** Address lookup has no yes for this workspace: what turning it on sends and to whom, or who can. */
function LookupOff({onTurnedOn}: {onTurnedOn: () => void}) {
  const t = useT();
  const context = useContext(AddressLookupContext);
  const [state, setState] = useState<'idle' | 'saving' | 'failed'>('idle');
  const turnOn = context?.turnOn;
  const company = addressLookupProviders[context?.platform ?? 'ios']?.company ?? '';
  return <div className="today-map__lookup">
    <p>{t(turnOn ? 'today.map.lookup_off' : 'today.map.lookup_off_ask', {company})}</p>
    {state === 'failed' && <p role="alert">{t('address_lookup.settings.save_failed')}</p>}
    {turnOn && <Button size="small" variant="secondary" aria-busy={state === 'saving' || undefined} aria-disabled={state === 'saving' || undefined} onClick={() => {
      // Not `disabled`, which would take the focus away.
      if (state === 'saving') return;
      setState('saving');
      turnOn().then(() => { setState('idle'); onTurnedOn(); }, () => setState('failed'));
    }}>{t('today.map.lookup_turn_on')}</Button>}
  </div>;
}

/** One record: what its pin stands for, with the way there and its page. */
function StopDetails({stop, heading, line, note, object, onBack, onNavigate}: {
  stop: Stop;
  heading: React.RefObject<HTMLHeadingElement | null>;
  line: string;
  note: {text: string; missing: boolean; note?: string};
  object: string | undefined;
  onBack: () => void;
  onNavigate: (route: string) => void;
}) {
  const t = useT();
  const newTabId = useId();
  const {record} = stop;
  const {route} = record;
  const address = readAddress(record.address);
  const directions = address ? mapsDirectionsUrl(address) : null;
  return <div className="today-map__details">
    <Button size="small" variant="quiet" className="today-map__all" onClick={onBack}><CaretLeft aria-hidden="true" />{t('today.map.all')}</Button>
    <p className="today-map__line">{line}</p>
    <h3 ref={heading} tabIndex={-1} className="today-map__heading">{record.name || t('today.card.unnamed')}</h3>
    {record.through?.map(field => <p key={field.key} className="today-map__through" aria-label={`${field.label}: ${field.text}`}>{field.text}</p>)}
    {address && <address className="today-map__address" aria-label={t('today.card.address')}>{addressLines(address).join(', ')}</address>}
    {(note.missing || note.note) && <p className="today-map__where">{note.missing ? note.text : note.note}</p>}
    <div className="today-map__actions">
      {directions && <a className="ui-button ui-button--primary ui-button--medium" href={directions} target="_blank" rel="noopener noreferrer" aria-describedby={newTabId}><span><NavigationArrow aria-hidden="true" weight="fill" />{t('today.card.directions')}</span></a>}
      {directions && <span id={newTabId} hidden>{t('today.card.new_tab')}</span>}
      {route && <a className="ui-button ui-button--secondary ui-button--medium" href={route} onClick={event => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) return;
        event.preventDefault();
        onNavigate(route);
      }}><span>{object ? t('today.map.open_record', {object: insideSentence(object)}) : t('today.map.open_plain')}</span></a>}
    </div>
  </div>;
}
