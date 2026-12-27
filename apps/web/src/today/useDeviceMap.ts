import {useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapFrame, type MapMissing, type MapPin, type MapPosition, type MapUnread, type MapView} from '../device/map';

/** How long the page waits before it asks again for what changed, after a request that failed. */
const RETRY_MS = 3000;
/** How long before the phone is told again what it did not hear: the map lies over the page meanwhile. */
const TELL_AGAIN_MS = 250;
const TELL_AGAIN_MOST_MS = 3000;

const pause = (milliseconds: number) => new Promise<void>(resolve => { setTimeout(resolve, milliseconds); });

/**
 * How often a phone that keeps refusing is told that a map is over. After
 * the last the shell still ends it by itself, once it has been silent for 15
 * seconds; a request for the next change that was given up here first waits
 * its 25 seconds out there. So at worst the map stays drawn for some 40
 * seconds (ADR 0041 §10).
 */
const HIDE_TIMES = 9;

/** Says `what` to the phone until it hears it, says the map is over, or it need not be said any more. */
async function tell(what: () => Promise<void>, needed: () => boolean): Promise<'heard' | 'gone' | 'over'> {
  for (let wait = TELL_AGAIN_MS; needed(); wait = Math.min(wait * 2, TELL_AGAIN_MOST_MS)) {
    try {
      await what();
      return 'heard';
    } catch (error) {
      if (error instanceof DeviceMapError && error.reason === 'gone') return 'gone';
    }
    await pause(wait);
  }
  return 'over';
}

let showings = 0;
/** A word for one showing of a map, never made twice. */
const newWord = () => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}-${showings += 1}`;

export type DeviceMapState =
  | {status: 'loading'}
  /** `placed` have a pin, those `approximate` only near their address, and `unplaced` no position, `missing` saying why; one in neither is not read yet. */
  | {status: 'ready'; placed: ReadonlySet<string>; unplaced: ReadonlySet<string>; approximate: ReadonlySet<string>; missing: ReadonlyMap<string, MapMissing>; pictureMissing: boolean}
  | {status: 'error'; reason: Exclude<MapUnread, 'loading'>};

/** Whether the phone shows the member on its map, as it last said; and what is going on or went wrong. */
export type OwnPosition = {shown: boolean; note: 'asking' | 'hiding' | 'denied' | 'failed' | 'still_shown' | null};
const nowhere: OwnPosition = {shown: false, note: null};

/** The part of the screen `slot` takes, in the web view's own points, zoomed or not. */
export function frameOf(slot: Element): MapFrame {
  const box = slot.getBoundingClientRect();
  const {offsetLeft = 0, offsetTop = 0, scale = 1} = window.visualViewport ?? {};
  return {x: (box.left - offsetLeft) * scale, y: (box.top - offsetTop) * scale, width: box.width * scale, height: box.height * scale};
}

/**
 * Whether anything of the page lies over `slot`: the map is drawn above the
 * whole page, so it must give way to a dialog or a drawer. Looked at in the
 * middle and just inside each corner and edge.
 */
export function isCovered(slot: Element): boolean {
  if (typeof document.elementFromPoint !== 'function') return false;
  const box = slot.getBoundingClientRect();
  if (box.width < 1 || box.height < 1) return true;
  const across = [box.left + 2, box.left + box.width / 2, box.right - 2];
  const down = [box.top + 2, box.top + box.height / 2, box.bottom - 2];
  return across.some(x => down.some(y => {
    const top = document.elementFromPoint(x, y);
    // Nothing there: the point is off the screen, not covered.
    return top !== null && top !== slot && !slot.contains(top);
  }));
}

const sameView = (a: MapView | undefined, b: MapView) => a !== undefined && a.covered === b.covered && a.selected === b.selected
  && a.frame.x === b.frame.x && a.frame.y === b.frame.y && a.frame.width === b.frame.width && a.frame.height === b.frame.height;

/**
 * Keeps the phone's map in step with the page while it is mounted: the
 * records it draws, the rectangle of `slot`, the chosen record, and what the
 * phone says back. The page has one session with the phone, opened with its
 * first records and named by a word. It stays open with no records and
 * after a read that failed, so the page always hears what changes; it ends
 * with the page. The records are asked for one time after another, so the
 * last ones stay. What covers the map, and that it is over, wait for nothing
 * and are said until the phone hears them: the map lies above the page.
 */
export function useDeviceMap(client: DeviceMapClient, {object, address, pins, approximate, selected, hidden, slot, onTapped, onChanged}: {
  object: string;
  address: string;
  /** `null` until they can be worded: nothing is drawn yet. */
  pins: readonly MapPin[] | null;
  /** What VoiceOver says of a pin that is only near its address. */
  approximate: string;
  selected: string | null;
  /** Nothing of the records may be seen, on the map either: its pins carry their names. */
  hidden: boolean;
  slot: RefObject<HTMLElement | null>;
  onTapped: (record: string) => void;
  /** The records may have changed: the page's own list is old. */
  onChanged: () => void;
}) {
  const [state, setState] = useState<DeviceMapState>({status: 'loading'});
  /** The phone last said that the workspace is locked, and has not read the records since. */
  const [locked, setLocked] = useState(false);
  const [map, setMap] = useState<number | undefined>();
  const [position, setPosition] = useState<OwnPosition>(nowhere);
  const [attempt, setAttempt] = useState(0);
  const latest = useRef({selected, hidden, onTapped, onChanged});
  latest.current = {selected, hidden, onTapped, onChanged};
  const mapRef = useRef<number | undefined>(undefined);
  const changeRef = useRef(0);
  const readRef = useRef(0);
  const turn = useRef(0);
  const alive = useRef(false);
  /** The word of the map shown or asked for now; none between two. */
  const word = useRef<string | undefined>(undefined);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const enqueue = useCallback((work: () => Promise<void>) => {
    queue.current = queue.current.then(work).catch(() => undefined);
  }, []);

  /** Whether it was opened again after the phone ended it, and nothing was heard since. */
  const reopened = useRef(false);
  const end = useCallback(() => {
    const over = word.current;
    word.current = undefined;
    mapRef.current = undefined;
    let times = 0;
    if (over !== undefined) void tell(() => client.hide(over), () => (times += 1) <= HIDE_TIMES);
  }, [client]);
  /** The phone ended the session `over`: it is opened again once by itself, then at the member's tap. */
  const ended = useCallback((over: string | undefined) => {
    if (over === undefined || word.current !== over) return;
    end();
    if (!alive.current) return;
    setMap(undefined);
    setPosition(nowhere);
    if (reopened.current) { setState({status: 'error', reason: 'failed'}); return; }
    reopened.current = true;
    setState({status: 'loading'});
    setAttempt(value => value + 1);
  }, [end]);
  const take = useCallback((answer: MapAnswer) => {
    if (answer.tapped !== null) latest.current.onTapped(answer.tapped);
    const {position: why} = answer;
    if (why !== null) setPosition({shown: false, note: why === 'denied' ? 'denied' : null});
    // One that was overtaken on the way says nothing else new.
    if (answer.change < changeRef.current) return;
    changeRef.current = answer.change;
    if (answer.unread === 'locked') setLocked(true);
    else if (answer.unread === null) setLocked(false);
    setState(answer.unread === null ? {status: 'ready', placed: new Set(answer.placed), unplaced: new Set(answer.unplaced), approximate: new Set(answer.approximate), missing: new Map(Object.entries(answer.missing)), pictureMissing: answer.pictureMissing}
      : answer.unread === 'loading' ? {status: 'loading'} : {status: 'error', reason: answer.unread});
    if (answer.read > readRef.current) {
      readRef.current = answer.read;
      latest.current.onChanged();
    }
  }, []);

  // The session ends with the page.
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      end();
    };
  }, [end]);

  /** The next request also tries again the addresses that could not be looked up. */
  const again = useRef(false);
  const asked = pins === null ? null : JSON.stringify(pins);
  useEffect(() => {
    if (asked === null) return;
    let current = true;
    const wanted = JSON.parse(asked) as MapPin[];
    enqueue(async () => {
      if (!current) return;
      const session = word.current ??= newWord();
      const needed = () => current && word.current === session;
      const heard = await tell(async () => {
        let answer: MapAnswer;
        try {
          const retry = again.current;
          answer = await client.show(session, object, address, wanted, {approximate, retry});
          if (retry) again.current = false;
        } catch (error) {
          // It is asked again until the phone answers; the list stays.
          if (needed() && !(error instanceof DeviceMapError && error.reason === 'gone')) setState({status: 'error', reason: 'failed'});
          throw error;
        }
        // Ended meanwhile, which the phone was told at once.
        if (word.current !== session) return;
        const opens = mapRef.current !== answer.map;
        if (opens) {
          mapRef.current = answer.map;
          changeRef.current = 0;
          readRef.current = answer.read;
        }
        take(answer);
        setMap(answer.map);
        // The page's list was read before the phone began to look for
        // changes of it: it is read once more, which opens nothing new.
        if (opens) latest.current.onChanged();
      }, needed);
      if (heard === 'gone') ended(session);
    });
    return () => { current = false; };
  }, [client, object, address, asked, approximate, attempt, enqueue, take, ended]);

  // Where the page leaves room, measured again whenever the page may have moved or covered it.
  const measure = useRef<() => void>(() => undefined);
  useLayoutEffect(() => {
    if (map === undefined) return;
    let sent: MapView | undefined;
    let frame = 0;
    let left = false;
    const send = () => {
      frame = 0;
      const element = slot.current;
      if (left || !element) return;
      const view: MapView = {frame: frameOf(element), covered: latest.current.hidden || isCovered(element), selected: latest.current.selected};
      if (sameView(sent, view)) return;
      sent = view;
      const number = turn.current += 1;
      // Beside whatever is being drawn. Only the last is worth repeating.
      const needed = () => !left && sent === view && mapRef.current === map;
      void tell(() => client.view(map, number, view), needed).then(heard => {
        if (heard === 'gone' && needed()) ended(word.current);
      });
    };
    const later = () => { if (frame === 0) frame = requestAnimationFrame(send); };
    measure.current = later;
    send();
    const mutations = new MutationObserver(later);
    mutations.observe(document.body, {childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'style', 'hidden', 'open', 'data-open']});
    const sizes = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(later);
    if (slot.current) sizes?.observe(slot.current);
    const {visualViewport} = window;
    window.addEventListener('resize', later);
    window.addEventListener('scroll', later, true);
    // A dialog that slides or fades in is over the map only once it has.
    document.addEventListener('transitionend', later, true);
    document.addEventListener('animationend', later, true);
    visualViewport?.addEventListener('resize', later);
    visualViewport?.addEventListener('scroll', later);
    return () => {
      left = true;
      measure.current = () => undefined;
      if (frame !== 0) cancelAnimationFrame(frame);
      mutations.disconnect();
      sizes?.disconnect();
      window.removeEventListener('resize', later);
      window.removeEventListener('scroll', later, true);
      document.removeEventListener('transitionend', later, true);
      document.removeEventListener('animationend', later, true);
      visualViewport?.removeEventListener('resize', later);
      visualViewport?.removeEventListener('scroll', later);
    };
  }, [client, map, slot, ended]);
  useLayoutEffect(() => { measure.current(); });

  // What the phone says back, for as long as the map is shown.
  useEffect(() => {
    if (map === undefined) return;
    const controller = new AbortController();
    const {signal} = controller;
    void (async () => {
      while (!signal.aborted) {
        try {
          const answer = await client.next(map, changeRef.current, signal);
          if (signal.aborted) return;
          reopened.current = false;
          if (answer) take(answer);
        } catch (error) {
          if (signal.aborted) return;
          if (error instanceof DeviceMapError && error.reason === 'gone') { ended(word.current); return; }
          await pause(RETRY_MS);
        }
      }
    })();
    return () => controller.abort();
  }, [client, map, take, ended]);

  // One request at a time, in the order of the taps: the last one stays.
  const wantedPosition = useRef<{map: number; shown: boolean} | undefined>(undefined);
  const positioning = useRef(false);
  const showPosition = useCallback((shown: boolean) => {
    const open = mapRef.current;
    if (open === undefined) return;
    wantedPosition.current = {map: open, shown};
    // Until the phone says otherwise, the member is where they were: on the map or not.
    setPosition(before => ({...before, note: shown ? 'asking' : 'hiding'}));
    if (positioning.current) return;
    positioning.current = true;
    void (async () => {
      for (let wanted = wantedPosition.current; wanted; wanted = wantedPosition.current) {
        const {map: on, shown: show} = wanted;
        let answer: MapPosition | 'failed';
        try {
          answer = await client.position(on, show);
        } catch {
          answer = 'failed';
        }
        const last = wantedPosition.current;
        // The same thing asked for again meanwhile is answered too.
        const over = last === wanted || (last?.map === on && last.shown === show);
        if (over) wantedPosition.current = undefined;
        if (!alive.current || mapRef.current !== on) continue;
        setPosition(before => ({
          shown: answer === 'failed' ? before.shown : answer === 'shown',
          note: !over ? before.note : answer === 'denied' ? 'denied' : answer !== 'failed' ? null : before.shown ? 'still_shown' : 'failed',
        }));
      }
      positioning.current = false;
    })();
  }, [client]);
  const retry = useCallback(() => { reopened.current = false; setState({status: 'loading'}); setAttempt(value => value + 1); }, []);
  /** Looks up again what could not be, with the map as it is meanwhile. */
  const lookAgain = useCallback(() => { again.current = true; setAttempt(value => value + 1); }, []);
  return {map, state: {...state, locked}, position, showPosition, retry, lookAgain};
}
