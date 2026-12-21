// The board's drag gesture as pure functions, so it is tested without a
// browser. A mouse drags as soon as it moves a little. A finger or pen must
// first rest on a card for a long press: moving before that is a scroll of
// the columns, which the browser keeps (`touch-action: pan-x pan-y`), and
// the card ignores the pointer until it is lifted.

/** How long a finger rests on a card before the card lifts. */
export const LONG_PRESS_MS = 400;
/** How far a finger may drift during the long press; further is a scroll. */
export const PRESS_SLOP = 8;
/** How far a mouse moves before a press becomes a drag, so a click stays a click. */
export const MOUSE_SLOP = 4;
/** The width of the band at each side of the columns that scrolls them while dragging. */
export const EDGE_ZONE = 56;
/** The fastest auto-scroll, in pixels per frame, at the very edge. */
export const EDGE_MAX_SPEED = 16;

export type PressKind = 'mouse' | 'touch' | 'pen';

export type BoardGesture =
  /** Pressed, intent not yet known. */
  | {phase: 'pressing'; kind: PressKind; startX: number; startY: number}
  /** The card is lifted and follows the pointer. */
  | {phase: 'dragging'; kind: PressKind; startX: number; startY: number; x: number; y: number}
  /** A scroll, a cancelled drag or a drop: ignored until the pointer is lifted. */
  | {phase: 'released'};

export function pressKind(pointerType: string): PressKind {
  return pointerType === 'touch' || pointerType === 'pen' ? pointerType : 'mouse';
}

export function beginPress(kind: PressKind, x: number, y: number): BoardGesture {
  return {phase: 'pressing', kind, startX: x, startY: y};
}

/** The gesture after the pointer moves to (x, y). */
export function movePress(state: BoardGesture, x: number, y: number): BoardGesture {
  if (state.phase === 'released') return state;
  if (state.phase === 'dragging') return {...state, x, y};
  const distance = Math.hypot(x - state.startX, y - state.startY);
  if (state.kind === 'mouse') return distance >= MOUSE_SLOP ? {...state, phase: 'dragging', x, y} : state;
  // A finger that moves before the long press is scrolling.
  return distance > PRESS_SLOP ? {phase: 'released'} : state;
}

/** The gesture when the long press completes: a resting press lifts the card. */
export function holdPress(state: BoardGesture): BoardGesture {
  return state.phase === 'pressing' ? {...state, phase: 'dragging', x: state.startX, y: state.startY} : state;
}

/** Escape, a cancelled pointer or a drop ends the gesture. */
export function endPress(): BoardGesture {
  return {phase: 'released'};
}

/**
 * How fast the columns scroll with the pointer at `x`, between the
 * columns' `left` and `right` edges: negative towards the start, positive
 * towards the end, faster nearer the edge, 0 away from both.
 */
export function edgeSpeed(x: number, left: number, right: number, zone = EDGE_ZONE, max = EDGE_MAX_SPEED): number {
  if (right - left <= zone * 2) zone = (right - left) / 4;
  if (zone <= 0) return 0;
  if (x < left + zone) return -Math.ceil(max * Math.min(1, (left + zone - x) / zone));
  if (x > right - zone) return Math.ceil(max * Math.min(1, (x - (right - zone)) / zone));
  return 0;
}

/** Which of `count` columns a strip scrolled to `scrollLeft` shows, for its page dots. */
export function pageOf(scrollLeft: number, scrollWidth: number, clientWidth: number, count: number): number {
  const range = scrollWidth - clientWidth;
  if (count <= 1 || range <= 0) return 0;
  return Math.max(0, Math.min(count - 1, Math.round((Math.abs(scrollLeft) / range) * (count - 1))));
}
