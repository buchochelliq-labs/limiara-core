// The swipe gesture on a list row, as pure functions so it is tested without
// a browser. Offsets are in CSS pixels: positive moves the row right and
// reveals its leading actions, negative moves it left and reveals its
// trailing ones. Rows use `touch-action: pan-y`, so the browser keeps
// vertical scrolling; a gesture is ours only once it is clearly sideways.

import type {RowSide} from './rowActions';

/** How far a pointer moves before its intent is decided. */
export const SWIPE_SLOP = 10;
/** The width of one revealed action; with the row's height it is well over 44pt. */
export const ACTION_WIDTH = 88;
/** Past this share of the revealed width, a released row stays open. */
export const OPEN_RATIO = 0.5;
/** Past this share of the row's width, a full swipe runs the first leading action, where that is allowed. */
export const FULL_SWIPE_RATIO = 0.6;

export type SwipeLimits = {
  /** Width of the leading and trailing action panels; 0 when a side has none. */
  leading: number;
  trailing: number;
  /** The row's width. */
  width: number;
  /** Whether the first leading action may run on a full swipe. */
  fullSwipe: boolean;
};

export type SwipeTracking =
  | {phase: 'pending'; startX: number; startY: number; base: number}
  | {phase: 'horizontal'; startX: number; base: number; offset: number}
  /** The pointer is scrolling the list: the row ignores it until it is lifted. */
  | {phase: 'vertical'};

export type SwipeEnd = {open: RowSide | null; full: boolean};

/** Where the row rests when `side` is open. */
export function restingOffset(side: RowSide | null, limits: Pick<SwipeLimits, 'leading' | 'trailing'>): number {
  return side === 'leading' ? limits.leading : side === 'trailing' ? -limits.trailing : 0;
}

export function beginSwipe(x: number, y: number, base = 0): SwipeTracking {
  return {phase: 'pending', startX: x, startY: y, base};
}

/** Past a side's panel, the row follows the finger at a third of its pace; a full swipe follows it fully. */
function clampOffset(offset: number, limits: SwipeLimits): number {
  if (offset > 0) {
    if (limits.leading === 0) return 0;
    if (limits.fullSwipe && limits.width > 0) return Math.min(offset, limits.width);
    return offset > limits.leading ? limits.leading + (offset - limits.leading) / 3 : offset;
  }
  if (limits.trailing === 0) return 0;
  return -offset > limits.trailing ? -(limits.trailing + (-offset - limits.trailing) / 3) : offset;
}

/**
 * The gesture after the pointer moves to (x, y). Intent is decided once the
 * pointer has moved `SWIPE_SLOP`: sideways only when it moved more across
 * than down, so a scroll that drifts is never taken for a swipe.
 */
export function moveSwipe(state: SwipeTracking, x: number, y: number, limits: SwipeLimits): SwipeTracking {
  if (state.phase === 'vertical') return state;
  if (state.phase === 'pending') {
    const dx = x - state.startX;
    const dy = y - state.startY;
    if (Math.max(Math.abs(dx), Math.abs(dy)) < SWIPE_SLOP) return state;
    if (Math.abs(dx) <= Math.abs(dy)) return {phase: 'vertical'};
    return {phase: 'horizontal', startX: state.startX, base: state.base, offset: clampOffset(state.base + dx, limits)};
  }
  return {...state, offset: clampOffset(state.base + x - state.startX, limits)};
}

/** Where a released row settles, and whether the release was a full swipe. */
export function endSwipe(state: SwipeTracking, limits: SwipeLimits, wasOpen: RowSide | null = null): SwipeEnd {
  // A tap or a scroll leaves the row as it was; a tap on an open row is the list's to close.
  if (state.phase !== 'horizontal') return {open: wasOpen, full: false};
  const {offset} = state;
  if (offset > 0 && limits.fullSwipe && limits.width > 0 && offset >= Math.max(limits.width * FULL_SWIPE_RATIO, limits.leading + ACTION_WIDTH / 2)) return {open: null, full: true};
  if (offset > 0 && offset >= limits.leading * OPEN_RATIO && limits.leading > 0) return {open: 'leading', full: false};
  if (offset < 0 && -offset >= limits.trailing * OPEN_RATIO && limits.trailing > 0) return {open: 'trailing', full: false};
  return {open: null, full: false};
}

/** Whether a gesture moved the row, so the click that ends it must not open the record. */
export function swiped(state: SwipeTracking | null): boolean {
  return state?.phase === 'horizontal';
}
