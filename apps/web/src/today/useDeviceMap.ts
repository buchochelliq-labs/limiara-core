import {useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {DeviceMapError, type DeviceMapClient, type MapAnswer, type MapFailure, type MapFrame, type MapPin, type MapView} from '../device/map';

/** How long the page waits before it asks again for what changed, after a request that failed. */
const RETRY_MS = 3000;

export type DeviceMapState =
  | {status: 'loading'}
  | {status: 'ready'; placed: ReadonlySet<string>; pictureMissing: boolean}
  | {status: 'error'; reason: MapFailure};

/** Whether the member is on the map: `asking` while the phone asks them. */
export type OwnPosition = 'off' | 'asking' | 'shown' | 'denied' | 'failed';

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
 * records it draws, the rectangle of `slot`, the chosen pin, and what the
 * phone says back. Requests go out one after another, so the last one is
 * what stays; the map ends with the page.
 */
export function useDeviceMap(client: DeviceMapClient, {object, address, pins, selected, slot, onTapped, onChanged}: {
  object: string;
  address: string;
  /** `null` until they can be worded: nothing is drawn yet. */
  pins: readonly MapPin[] | null;
  selected: number | null;
  slot: RefObject<HTMLElement | null>;
  onTapped: (record: string) => void;
  /** Which records have a pin changed by itself: the page's own list may be old. */
  onChanged: () => void;
}) {
  const [state, setState] = useState<DeviceMapState>({status: 'loading'});
  const [map, setMap] = useState<number | undefined>();
  const [position, setPosition] = useState<OwnPosition>('off');
  const [attempt, setAttempt] = useState(0);
  const latest = useRef({selected, onTapped, onChanged});
  latest.current = {selected, onTapped, onChanged};
  const mapRef = useRef<number | undefined>(undefined);
  const changeRef = useRef(0);
  const placedRef = useRef('');
  const alive = useRef(false);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const enqueue = useCallback((work: () => Promise<void>) => {
    queue.current = queue.current.then(work).catch(() => undefined);
  }, []);

  /** The map is over, for whatever reason: nothing about it is shown as if it were still there. */
  const lost = useCallback((error: unknown) => {
    mapRef.current = undefined;
    if (!alive.current) return;
    setMap(undefined);
    setPosition('off');
    setState({status: 'error', reason: error instanceof DeviceMapError ? error.reason : 'failed'});
  }, []);
  const take = useCallback((answer: MapAnswer) => {
    changeRef.current = answer.change;
    placedRef.current = answer.placed.join('\n');
    setState({status: 'ready', placed: new Set(answer.placed), pictureMissing: answer.pictureMissing});
  }, []);

  // Ends the map with the page, whatever is still out before it.
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      enqueue(async () => {
        const open = mapRef.current;
        mapRef.current = undefined;
        if (open !== undefined) await client.hide(open);
      });
    };
  }, [client, enqueue]);

  const asked = pins === null ? null : JSON.stringify(pins);
  useEffect(() => {
    if (asked === null) return;
    let current = true;
    enqueue(async () => {
      if (!current) return;
      const before = mapRef.current;
      const wanted = JSON.parse(asked) as MapPin[];
      if (wanted.length === 0) {
        // Nothing to draw is no map at all.
        mapRef.current = undefined;
        if (alive.current) {
          setMap(undefined);
          setPosition('off');
          setState({status: 'ready', placed: new Set(), pictureMissing: false});
        }
        if (before !== undefined) await client.hide(before);
        return;
      }
      try {
        const answer = await client.show(object, address, wanted, before);
        mapRef.current = answer.map;
        if (!alive.current) return;
        take(answer);
        setMap(answer.map);
        if (before !== undefined && before !== answer.map) setPosition('off');
      } catch (error) {
        lost(error);
        // What the shell last drew is no longer what the page lists.
        if (before !== undefined) await client.hide(before);
      }
    });
    return () => { current = false; };
  }, [client, object, address, asked, attempt, enqueue, take, lost]);

  // Where the page leaves room, measured again whenever the page may have moved or covered it.
  const measure = useRef<() => void>(() => undefined);
  useLayoutEffect(() => {
    if (map === undefined) return;
    let sent: MapView | undefined;
    let frame = 0;
    let ended = false;
    const send = () => {
      frame = 0;
      const element = slot.current;
      if (ended || !element) return;
      const view: MapView = {frame: frameOf(element), covered: isCovered(element), selected: latest.current.selected};
      if (sameView(sent, view)) return;
      sent = view;
      enqueue(async () => {
        // A newer one follows: only the last is worth sending.
        if (ended || sent !== view || mapRef.current !== map) return;
        try {
          await client.view(map, view);
        } catch (error) {
          if (sent === view) sent = undefined;
          if (error instanceof DeviceMapError && error.reason === 'gone') lost(error);
        }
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
      ended = true;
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
  }, [client, map, slot, enqueue, lost]);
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
          if (!answer) continue;
          const before = placedRef.current;
          take(answer);
          if (placedRef.current !== before) latest.current.onChanged();
          if (answer.tapped !== null) latest.current.onTapped(answer.tapped);
        } catch (error) {
          if (signal.aborted) return;
          if (error instanceof DeviceMapError && error.reason === 'gone') { lost(error); return; }
          await new Promise(resolve => setTimeout(resolve, RETRY_MS));
        }
      }
    })();
    return () => controller.abort();
  }, [client, map, take, lost]);

  const showPosition = useCallback((shown: boolean) => {
    const open = mapRef.current;
    if (open === undefined) return;
    setPosition(shown ? 'asking' : 'off');
    // Not in the queue: the phone's question can stay on screen for long.
    client.position(open, shown).then(answer => {
      if (alive.current && mapRef.current === open) setPosition(answer);
    }).catch(() => {
      if (alive.current && mapRef.current === open) setPosition('failed');
    });
  }, [client]);
  const retry = useCallback(() => { setState({status: 'loading'}); setAttempt(value => value + 1); }, []);
  return {state, position, showPosition, retry};
}
