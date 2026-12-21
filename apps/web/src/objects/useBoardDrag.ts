import {useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import type {ObjectRecord} from './api';
import {beginPress, edgeSpeed, endPress, holdPress, LONG_PRESS_MS, movePress, pressKind, type BoardGesture} from './boardGesture';

/** A card lifted off the board: where it came from, the column under the pointer, and its size for the slot it leaves. */
export type BoardDrag = {record: ObjectRecord; from: string; over: string | null; width: number; height: number};

type Options = {
  /** Whether cards may be dragged at all: the member may edit the field and no move is saving. */
  enabled: boolean;
  /** The scrolling strip of columns, which auto-scrolls near its edges. */
  scroller: RefObject<HTMLElement | null>;
  onStart: (drag: BoardDrag) => void;
  /** A card dropped on another column. */
  onDrop: (record: ObjectRecord, from: string, to: string) => void;
  /** A drag that ended where it started, or with Escape. */
  onCancel: (drag: BoardDrag) => void;
};

/** The column under (x, y), when it is one of this board's. */
function columnAt(scroller: HTMLElement | null, x: number, y: number): string | null {
  const element = typeof document.elementFromPoint === 'function' ? document.elementFromPoint(x, y) : null;
  const column = element?.closest<HTMLElement>('[data-board-column]');
  return column && scroller?.contains(column) ? column.dataset.boardColumn ?? null : null;
}

/**
 * Dragging cards between columns with pointer events (boardGesture.ts has
 * the rules). The lifted card is drawn by the board as a "ghost" that this
 * hook positions under the pointer without re-rendering the board; the
 * board re-renders only when the column under the pointer changes.
 */
export function useBoardDrag({enabled, scroller, onStart, onDrop, onCancel}: Options) {
  const [drag, setDrag] = useState<BoardDrag | null>(null);
  const ghostRef = useRef<HTMLDivElement>(null);
  const current = useRef<BoardDrag | null>(null);
  const gesture = useRef<BoardGesture>(endPress());
  const pointer = useRef({x: 0, y: 0});
  const offset = useRef({x: 0, y: 0});
  const frame = useRef(0);
  const detach = useRef<() => void>(() => undefined);
  const suppressClick = useRef(false);
  const callbacks = useRef({onStart, onDrop, onCancel});
  callbacks.current = {onStart, onDrop, onCancel};

  const place = useCallback(() => {
    const ghost = ghostRef.current;
    if (ghost) ghost.style.transform = `translate3d(${pointer.current.x - offset.current.x}px, ${pointer.current.y - offset.current.y}px, 0)`;
  }, []);

  const track = useCallback(() => {
    const lifted = current.current;
    if (!lifted) return;
    const over = columnAt(scroller.current, pointer.current.x, pointer.current.y);
    if (over !== lifted.over) {
      current.current = {...lifted, over};
      setDrag(current.current);
    }
  }, [scroller]);

  const settle = useCallback((dropped: boolean) => {
    const lifted = current.current;
    current.current = null;
    cancelAnimationFrame(frame.current);
    document.body.classList.remove('record-board-dragging');
    setDrag(null);
    // The click that ends a drag must not open the card.
    suppressClick.current = true;
    window.setTimeout(() => { suppressClick.current = false; }, 0);
    if (!lifted) return;
    if (dropped && lifted.over && lifted.over !== lifted.from) callbacks.current.onDrop(lifted.record, lifted.from, lifted.over);
    else callbacks.current.onCancel(lifted);
  }, []);

  const lift = useCallback((lifted: BoardDrag) => {
    current.current = lifted;
    setDrag(lifted);
    document.body.classList.add('record-board-dragging');
    callbacks.current.onStart(lifted);
    const scroll = () => {
      const strip = scroller.current;
      if (!strip || !current.current) return;
      const rect = strip.getBoundingClientRect();
      const speed = edgeSpeed(pointer.current.x, rect.left, rect.right);
      if (speed !== 0) {
        strip.scrollLeft += speed;
        track();
      }
      frame.current = requestAnimationFrame(scroll);
    };
    frame.current = requestAnimationFrame(scroll);
  }, [scroller, track]);

  useLayoutEffect(() => { if (drag) place(); }, [drag, place]);

  // A board that goes away mid-gesture leaves no listeners behind.
  useEffect(() => () => {
    detach.current();
    cancelAnimationFrame(frame.current);
    document.body.classList.remove('record-board-dragging');
  }, []);

  /** Pointer handlers for a card in column `from`. */
  const cardHandlers = (record: ObjectRecord, from: string) => ({
    onPointerDown: (event: React.PointerEvent<HTMLElement>) => {
      if (!enabled || current.current || !event.isPrimary) return;
      const kind = pressKind(event.pointerType);
      if (kind === 'mouse' && event.button !== 0) return;
      if (event.target instanceof Element && event.target.closest('[data-board-no-drag]')) return;
      detach.current();
      const rect = event.currentTarget.getBoundingClientRect();
      const id = event.pointerId;
      pointer.current = {x: event.clientX, y: event.clientY};
      offset.current = {x: event.clientX - rect.left, y: event.clientY - rect.top};
      gesture.current = beginPress(kind, event.clientX, event.clientY);
      const start = () => lift({record, from, over: from, width: rect.width, height: rect.height});
      const timer = kind === 'mouse' ? undefined : window.setTimeout(() => {
        gesture.current = holdPress(gesture.current);
        if (gesture.current.phase === 'dragging') start();
      }, LONG_PRESS_MS);
      const finish = () => {
        window.clearTimeout(timer);
        window.removeEventListener('pointermove', move);
        window.removeEventListener('pointerup', up);
        window.removeEventListener('pointercancel', cancel);
        window.removeEventListener('keydown', key, true);
        window.removeEventListener('touchmove', hold);
        window.removeEventListener('contextmenu', menu, true);
        gesture.current = endPress();
        detach.current = () => undefined;
      };
      const move = (moved: PointerEvent) => {
        if (moved.pointerId !== id) return;
        const before: BoardGesture = gesture.current;
        const after = movePress(before, moved.clientX, moved.clientY);
        gesture.current = after;
        pointer.current = {x: moved.clientX, y: moved.clientY};
        if (after.phase === 'released') { finish(); return; }
        if (before.phase === 'pressing' && after.phase === 'dragging') start();
        if (after.phase === 'dragging') {
          moved.preventDefault();
          place();
          track();
        }
      };
      const up = (lifted: PointerEvent) => {
        if (lifted.pointerId !== id) return;
        const dragging = current.current !== null;
        finish();
        if (dragging) {
          pointer.current = {x: lifted.clientX, y: lifted.clientY};
          track();
          settle(true);
        }
      };
      const cancel = (cancelled: PointerEvent) => {
        if (cancelled.pointerId !== id) return;
        const dragging = current.current !== null;
        finish();
        if (dragging) settle(false);
      };
      const key = (pressed: KeyboardEvent) => {
        if (pressed.key !== 'Escape' || !current.current) return;
        pressed.preventDefault();
        pressed.stopPropagation();
        finish();
        settle(false);
      };
      // Once a card is lifted, a finger moves the card, not the page.
      const hold = (touch: TouchEvent) => { if (current.current && touch.cancelable) touch.preventDefault(); };
      // A long press is the card's, not the browser's callout.
      const menu = (opened: Event) => { if (kind !== 'mouse') opened.preventDefault(); };
      window.addEventListener('pointermove', move);
      window.addEventListener('pointerup', up);
      window.addEventListener('pointercancel', cancel);
      window.addEventListener('keydown', key, true);
      window.addEventListener('touchmove', hold, {passive: false});
      window.addEventListener('contextmenu', menu, true);
      detach.current = finish;
    },
    onClickCapture: (event: React.MouseEvent) => {
      if (!suppressClick.current) return;
      event.preventDefault();
      event.stopPropagation();
    },
  });

  return {drag, ghostRef, cardHandlers};
}
