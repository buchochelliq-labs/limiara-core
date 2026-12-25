/** How long after a press the second of a double one may still be on its way. */
export const SECOND_PRESS_MS = 600;
/** How far from the first the second of a double press may land, in CSS pixels. */
const NEAR = 30;
/** What follows letting go of a press, a finger's click included, is over by then. */
const LETTING_GO_MS = 100;
/** Held longer than this, a press is taken for one whose end the page was never told of. */
const HELD_MS = 4_000;

const types = ['pointerdown', 'pointerup', 'pointercancel', 'mousedown', 'mouseup', 'click', 'dblclick'] as const;

/**
 * Keeps the second press of a double click, and any that follow it as fast,
 * from the page behind something the first one took away. Only a press soon
 * after `first` and in its place is held back. One elsewhere, one later, and
 * any from the keyboard are not, and nor is what follows a `first` that came
 * from the keyboard.
 */
export function holdSecondPress(first: {detail: number; clientX: number; clientY: number}): void {
  if (first.detail === 0) return;
  const over = performance.now() + SECOND_PRESS_MS;
  let timer: number | undefined;
  /** Until when what comes belongs to a press held back, wherever it ends. */
  let mine = 0;
  const stop = () => {
    window.clearTimeout(timer);
    for (const type of types) window.removeEventListener(type, hold, true);
  };
  const stopIn = (ms: number) => { window.clearTimeout(timer); timer = window.setTimeout(stop, ms); };
  const hold = (event: MouseEvent) => {
    if (event.type === 'click' && event.detail === 0) return;
    const now = performance.now();
    const near = Math.hypot(event.clientX - first.clientX, event.clientY - first.clientY) <= NEAR;
    const down = event.type === 'pointerdown' || event.type === 'mousedown';
    // A press that starts elsewhere is the member's own, to its end.
    if (!near && down) mine = 0;
    if (!near && now >= mine) return;
    event.stopPropagation();
    // Nor does it move the focus, select a word, tick a box or follow a link.
    event.preventDefault();
    if (down) {
      mine = now + HELD_MS;
      stopIn(HELD_MS);
    } else {
      mine = Math.min(mine, now + LETTING_GO_MS);
      stopIn(Math.max(LETTING_GO_MS, over - now));
    }
  };
  for (const type of types) window.addEventListener(type, hold, true);
  stopIn(SECOND_PRESS_MS);
}
