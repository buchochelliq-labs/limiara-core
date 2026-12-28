import React, {useCallback, useEffect, useId, useMemo, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {CaretLeft} from '@phosphor-icons/react';
import {Button, Modal} from '../components/ui';
import {noDeviceMap, type DeviceMapClient, type MapPin, type MapRoute, type MapRouteMissing, type MapWays} from '../device/map';
import {useT, type MessageId} from '../i18n';
import {addressLines, isMaskedValue, readAddress} from '../objects/address';
import {DirectionsLink, useDirections} from '../objects/Directions';
import type {CardAction, CardJourney} from './api';
import type {ShownRecord} from './format';
import {LookupOff, mapFailures, useOnline} from './TodayMap';
import {useDeviceMap} from './useDeviceMap';
import {useMapLayer} from './useMapLayer';
import {arrives, setOff, wayTo, type Way, type Ways} from './ways';

/** How long the page waits for the message to come to the front before it takes it that it did not. */
const MESSAGE_MS = 2_500;
/** How often a route is asked for again by itself, after the phone gave one up. */
const MOST_AGAIN = 1;
const TICK_MS = 15_000;

/** The time, read again every so often and whenever the app is back in front. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const read = () => setNow(Date.now());
    const timer = setInterval(read, TICK_MS);
    document.addEventListener('visibilitychange', read);
    return () => { clearInterval(timer); document.removeEventListener('visibilitychange', read); };
  }, []);
  return now;
}

/** Whether the member is in the app: not until they are back from the message, when one was just opened. */
function useBack(opened: boolean): boolean {
  const [back, setBack] = useState(!opened);
  useEffect(() => {
    if (back) return;
    let left = document.visibilityState === 'hidden';
    const timer = setTimeout(() => { if (!left) setBack(true); }, MESSAGE_MS);
    const onChange = () => {
      if (document.visibilityState === 'hidden') left = true;
      else if (left) setBack(true);
    };
    document.addEventListener('visibilitychange', onChange);
    return () => { clearTimeout(timer); document.removeEventListener('visibilitychange', onChange); };
  }, [back]);
  return back;
}

type T = ReturnType<typeof useT>;
const clock = (t: T, at: number) => t.intl.formatTime(new Date(at), {hour: '2-digit', minute: '2-digit'});
/** A time to put in a sentence, with its hour: Portuguese takes another article at one o'clock. */
const at = (t: T, time: number) => ({time: clock(t, time), hour: new Date(time).getHours()});
function duration(t: T, seconds: number): string {
  const minutes = Math.max(1, Math.round(seconds / 60));
  return minutes < 60 ? t('today.way.minutes', {minutes}) : t('today.way.hours', {hours: Math.floor(minutes / 60), minutes: minutes % 60});
}
/** As the shell rounds it: to 100 metres, or whole kilometres from 100 on. */
function distance(t: T, metres: number): string {
  return metres < 1000 ? t('today.way.metres', {count: t.intl.formatNumber(metres)})
    : t('today.way.kilometres', {count: t.intl.formatNumber(metres / 1000, {maximumFractionDigits: metres < 100_000 ? 1 : 0})});
}

/** About when the member arrives, until that has passed. */
export function aboutArrival(t: T, way: Way | undefined, now: number): string | null {
  return way?.arrivesAt !== undefined && way.arrivesAt > now ? t('today.way.about', at(t, way.arrivesAt)) : null;
}

/** On the next card, while the member is on the way: opens the route again, with about when they arrive. */
export function JourneyOpener({journey, record, ways, map, onOpen}: {journey: CardJourney; record: string; ways: Ways; /** Whether this device draws the route. */ map: boolean; onOpen: () => void}) {
  const t = useT();
  const arrival = aboutArrival(t, wayTo(ways, record, journey), useNow());
  return <div className="today-next__way">
    <Button variant="secondary" size="medium" className="today-action" aria-haspopup="dialog" onClick={onOpen}>{t(map ? 'today.way.open' : 'today.way.title')}</Button>
    {arrival && <p>{arrival}</p>}
  </div>;
}

const whyNot = {
  denied: 'today.way.denied', off: 'today.way.location_off', imprecise: 'today.way.imprecise', not_found: 'today.way.not_found',
  failed: 'today.way.failed', later: 'today.way.failed', no_pin: 'today.way.no_position', too_many: 'today.way.too_many',
} as const satisfies Record<Exclude<MapRouteMissing, 'lookup_off' | 'not_allowed'>, MessageId>;

type Asked = {status: 'asking'} | {status: 'none'; why: MapRouteMissing} | {status: 'found'; seconds: number; metres: number; at: number; /** Whether the shell says when the member arrives: not for a very long way. */ timed: boolean; /** The map it was drawn on, while the line is. */ map?: number};

/**
 * The way to a record the member is travelling to (ADR 0041 §10), over the
 * whole screen: the phone's map with the route on it, about when they
 * arrive, and what to do on the way. The route is asked for once each time
 * the screen opens, or when the member asks again; the phone alone knows
 * where it starts. Without one, or on a device with no maps to draw with,
 * the rest is as it is. Only what the shell can do is offered: directions
 * and the message each where it opens them.
 */
export function Journey({map: drawing, texts, journey, record, period, ways, left, message, start, busy, failure, onStart, onUndo, onMessage, onChanged, onClose}: {
  /** The device's maps, whichever they are; `null` where it has none. */
  map: DeviceMapClient | null;
  /** Whether the shell opens the message again. */
  texts: boolean;
  journey: CardJourney;
  record: ShownRecord;
  period: string;
  ways: Ways;
  /** When the member set off, when they did just now. */
  left: number | undefined;
  /** A message was just opened: the member is not back yet. */
  message: boolean;
  /** What comes after the way, when it takes one press. */
  start: CardAction | undefined;
  busy: string | null;
  /** Why the last action was not saved. */
  failure: React.ReactNode;
  onStart: (action: CardAction) => void;
  onUndo: (action: CardAction) => void;
  onMessage: () => void;
  onChanged: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const client = drawing ?? noDeviceMap;
  const directions = useDirections();
  const online = useOnline();
  const back = useBack(message);
  const now = useNow();
  const titleId = useId();
  const layerRef = useRef<HTMLDivElement>(null);
  const slotRef = useRef<HTMLDivElement>(null);
  const titleRef = useRef<HTMLHeadingElement>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  /** The member's yes to the phone sending where it is, as the shell keeps it; undefined until it says. */
  const [yes, setYes] = useState<MapWays>();
  const agreed = yes?.allowed;
  /** The yes could not be read: said, and read again when the member asks. */
  const [unread, setUnread] = useState(false);
  const [reads, setReads] = useState(0);
  const [notKept, setNotKept] = useState(false);
  useEffect(() => {
    if (!drawing) return;
    const controller = new AbortController();
    void drawing.ways(controller.signal).catch(() => null).then(ways => {
      if (controller.signal.aborted) return;
      setUnread(ways === null);
      if (ways) setYes(ways);
    });
    return () => controller.abort();
  }, [drawing, reads]);
  // No map says that the record changed: the card is read again as the screen opens and as the app comes back.
  useEffect(() => {
    if (drawing) return;
    onChanged();
    const onShown = () => { if (document.visibilityState === 'visible') onChanged(); };
    document.addEventListener('visibilitychange', onShown);
    return () => document.removeEventListener('visibilitychange', onShown);
  }, [drawing, onChanged]);
  const [undoing, setUndoing] = useState(false);
  useState(() => { if (left !== undefined) setOff(ways, record.id, journey, left); });
  const name = record.name || t('today.card.unnamed');
  // The address the journey names: the record may have others.
  const address = readAddress(journey.to);
  const masked = isMaskedValue(journey.to);

  const focusTitle = useCallback(() => {
    const at = document.activeElement;
    if (at === document.body || at === null || layerRef.current?.contains(at)) titleRef.current?.focus({preventScroll: true});
  }, []);
  useMapLayer(layerRef, onClose);
  // At the start, and once the member is back from the message: afterwards the focus is theirs.
  useEffect(focusTitle, [back, focusTitle]);

  const pins = useMemo<MapPin[]>(() => [{record: record.id, look: 'next', detail: ''}], [record.id]);
  const approximate = t('today.map.approximate');
  const {map, state, retry, lookAgain} = useDeviceMap(client, {
    object: journey.object, address: journey.address, pins, approximate, selected: record.id, hidden: false, slot: slotRef, onTapped: () => undefined, onChanged,
  });
  const ready = state.status === 'ready' ? state : undefined;
  const placed = ready?.placed.has(record.id) === true;

  const alive = useRef(false);
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const wanted = useRef({again: 0, wants: true});
  const latest = useRef({ways, journey});
  latest.current = {ways, journey};
  /** Asked for when all is there, once; `true` again when the phone gave it up or the member asks. */
  const [wants, setWants] = useState(true);
  const visible = document.visibilityState !== 'hidden';
  useEffect(() => {
    if (!wants || !wanted.current.wants || !agreed || !back || !online || !visible || !placed || map === undefined) return;
    wanted.current.wants = false;
    setWants(false);
    setAsked({status: 'asking'});
    void (async () => {
      let found: MapRoute;
      try {
        found = await client.route(map, record.id);
      } catch {
        found = {outcome: 'failed'};
      }
      if (!alive.current) return;
      if (found.outcome === 'later' && wanted.current.again < MOST_AGAIN) {
        wanted.current = {again: wanted.current.again + 1, wants: true};
        setWants(true);
      } else if (found.outcome === 'found') {
        const at = Date.now();
        arrives(latest.current.ways, record.id, latest.current.journey, found.arrivesAt);
        setAsked({status: 'found', seconds: found.seconds, metres: found.metres, at, timed: found.arrivesAt !== undefined, map});
      } else if (found.outcome === 'not_allowed') {
        // Taken back since: the member is asked again.
        setAsked(null);
        setYes(current => current && {...current, allowed: false});
      } else {
        setAsked({status: 'none', why: found.outcome});
      }
    })();
  }, [wants, agreed, back, online, visible, placed, map, client, record.id, now]);
  // Read again, the phone draws the map without the line.
  useEffect(() => { if (!placed) setAsked(current => current?.status === 'found' && current.map !== undefined ? {...current, map: undefined} : current); }, [placed]);
  const agree = async () => {
    setNotKept(false);
    try {
      await client.allowWays(true);
      if (alive.current) { wanted.current = {again: 0, wants: true}; setWants(true); setYes(current => current && {...current, allowed: true}); }
    } catch {
      if (alive.current) setNotKept(true);
    }
  };
  const ask = () => { wanted.current = {again: 0, wants: true}; setWants(true); };

  const way = wayTo(ways, record.id, journey);
  const known = aboutArrival(t, way, now);
  const found = asked?.status === 'found' && (known || (!asked.timed && way)) && state.status !== 'error' ? asked : undefined;
  const missing = ready?.unplaced.has(record.id) ? ready.missing.get(record.id) ?? 'none' : undefined;
  const lookup = missing === 'off' || missing === 'undecided' || (asked?.status === 'none' && asked.why === 'lookup_off');
  const again = <Button size="small" variant="secondary" onClick={ask}>{t('common.try_again')}</Button>;
  const notice = ((): {text: string; action?: React.ReactNode} | null => {
    if (masked) return {text: t('today.map.hidden_address')};
    if (!address) return {text: t('today.map.no_address')};
    if (!drawing) return null;
    if (!online && !found) return {text: t(known ? 'today.way.no_signal_since' : 'today.way.no_signal')};
    if (lookup) return null;
    if (missing === 'looking') return {text: t('today.map.looking')};
    if (missing === 'waiting') return {text: t('today.way.failed'), action: <Button size="small" variant="secondary" onClick={lookAgain}>{t('common.try_again')}</Button>};
    if (missing === 'not_found') return {text: t('today.way.not_on_map')};
    if (missing) return {text: t('today.way.no_position')};
    if (unread) return {text: t('today.way.failed'), action: <Button size="small" variant="secondary" onClick={() => setReads(count => count + 1)}>{t('common.try_again')}</Button>};
    if (asked?.status === 'none' && asked.why !== 'lookup_off' && asked.why !== 'not_allowed') return {text: t(whyNot[asked.why]), ...(asked.why === 'not_found' || asked.why === 'no_pin' || asked.why === 'too_many' ? {} : {action: again})};
    return null;
  })();
  // One from before is shown only without a signal, where the notice says that it is.
  const arrival = found || (!online && address && !masked) ? known : null;
  const consent = agreed === false && placed && !notice && !lookup;
  const street = found && ready?.approximate.has(record.id) === true;
  const far = found && distance(t, found.metres);
  /** A route was found and is not shown any more: the arrival passed, the address changed, or the map was drawn again without the line. */
  const gone = asked?.status === 'found' && placed && !notice && !lookup && (!found || asked.map !== map);
  const press = (work: () => void) => () => { if (busy === null) work(); };

  return createPortal(<div ref={layerRef} className={`today-map today-way${drawing ? '' : ' today-way--no-map'}`} role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}
    onPointerDown={event => event.stopPropagation()} onClick={event => event.stopPropagation()} onContextMenu={event => event.stopPropagation()}>
    <header className="today-map__header today-way__header">
      <Button size="medium" variant="secondary" onClick={onClose}><CaretLeft aria-hidden="true" />{t('today.way.back')}</Button>
      <h2 ref={titleRef} id={titleId} tabIndex={-1} className="today-map__title today-map__heading">{t('today.way.title')}</h2>
      {journey.undo && journey.undo.fields.length === 0 && <Button size="medium" variant="secondary" aria-haspopup="dialog" aria-disabled={busy !== null || undefined} onClick={press(() => setUndoing(true))}>{journey.undo.label}</Button>}
    </header>
    <div className="today-map__notices" role="status">
      {notice && <div className="today-map__notice today-way__notice"><p>{notice.text}</p>{notice.action}</div>}
      {!notice && placed && ready?.pictureMissing && <p className="today-map__notice">{t('today.way.picture_missing')}</p>}
    </div>
    {drawing && <div ref={slotRef} className="today-map__slot">
      {state.status === 'loading' && <div className="today-map__message"><p>{t('today.map.loading')}</p></div>}
      {state.status === 'error' && <div className="today-map__message">
        <p role="alert">{t(mapFailures[state.reason])}</p>
        <Button size="small" variant="secondary" onClick={retry}>{t('common.try_again')}</Button>
      </div>}
    </div>}
    <div className="today-map__sheet today-way__sheet">
      <p className="today-map__line">{[period, t('today.map.next')].filter(Boolean).join(' \u00b7 ')}</p>
      <h3 className="today-map__heading">{name}</h3>
      {address && <address className="today-map__address">{addressLines(address).join(', ')}</address>}
      {arrival || found ? <dl className="today-way__facts">
        {arrival && <div><dt>{t('today.way.arrive')}</dt><dd>{arrival}</dd></div>}
        {found && <div><dt>{now - found.at < 60_000 ? t('today.way.by_car', {distance: far ?? ''}) : t('today.way.by_car_at', {distance: far ?? '', time: clock(t, found.at)})}</dt><dd>{duration(t, found.seconds)}</dd></div>}
      </dl> : way?.leftAt !== undefined ? <p className="today-map__where">{t('today.way.since', {time: clock(t, way.leftAt)})}</p> : null}
      {asked?.status === 'asking' && <p className="today-map__where">{t('today.way.asking')}</p>}
      {street && <p className="today-map__where">{t('today.way.to_street')}</p>}
      <p className="sr-only" role="status">{found && `${known && way?.arrivesAt !== undefined ? t('today.way.found', {...at(t, way.arrivesAt), duration: duration(t, found.seconds), distance: far ?? ''}) : `${duration(t, found.seconds)}. ${t('today.way.by_car', {distance: far ?? ''})}.`}${street ? ` ${t('today.way.to_street')}` : ''}`}</p>
      {lookup && <LookupOff onTurnedOn={() => { lookAgain(); ask(); }} />}
      {consent && <div className="today-map__lookup"><p>{t('today.way.consent', {company: yes?.company ?? ''})}</p>
        {notKept && <p role="alert">{t('navigation.settings.not_kept')}</p>}
        <Button size="medium" variant="secondary" onClick={() => { void agree(); }}>{t('today.way.open')}</Button></div>}
      {gone && <Button size="medium" variant="secondary" onClick={ask}>{t('today.way.open')}</Button>}
      {failure}
      <div className="today-way__actions">
        {directions.here && <DirectionsLink address={journey.to} label={t('today.way.navigate')} className="ui-button ui-button--primary ui-button--medium today-way__navigate" />}
        {journey.message && texts && <Button size="medium" variant="secondary" aria-disabled={busy !== null || undefined} onClick={press(onMessage)}>{t('today.way.send_again')}</Button>}
        {start && <Button size="medium" variant="secondary" aria-disabled={busy !== null || undefined} aria-busy={busy === start.name || undefined} onClick={press(() => onStart(start))}>{start.label}</Button>}
      </div>
    </div>
    {undoing && journey.undo && createPortal(<Modal title={journey.undo.label} onClose={() => setUndoing(false)}>
      <div className="today-way__undo">
        <p>{t('today.way.undo', {record: name})}</p>
        <Button onClick={() => { setUndoing(false); if (journey.undo) onUndo(journey.undo); }}>{journey.undo.label}</Button>
        <Button variant="quiet" onClick={() => setUndoing(false)}>{t('common.cancel')}</Button>
      </div>
    </Modal>, document.body)}
  </div>, document.body);
}
