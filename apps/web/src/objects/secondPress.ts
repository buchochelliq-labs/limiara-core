/** How long after a press the second of a double one may still be on its way. */
export const SECOND_PRESS_MS = 600;
/** How far from the first the second of a double press may land, in CSS pixels. */
const NEAR = 30;
/** What follows letting go of a press, a finger's click included, is over by then. */
const LETTING_GO_MS = 100;

const types = ['pointerdown', 'pointerup', 'pointercancel', 'mousedown', 'mouseup', 'click', 'dblclick'] as const;

/**
 * Keeps the second press of a double click from the page behind something the
 * first one took away. Only a press soon after `first` and in its place is
 * held back. One elsewhere, one later, and any from the keyboard are not, and
 * nor is what follows a `first` that came from the keyboard.
 */
export function holdSecondPress(first: {detail: number; clientX: number; clientY: number}): void {
  if (first.detail === 0) return;
  let timer: number | undefined;
  /** A second press is under way: what belongs to it is held back however long it is held. */
  let held = false;
  const stop = () => {
    window.clearTimeout(timer);
    for (const type of types) window.removeEventListener(type, hold, true);
  };
  const hold = (event: MouseEvent) => {
    if (event.type === 'click' && event.detail === 0) return;
    const near = Math.hypot(event.clientX - first.clientX, event.clientY - first.clientY) <= NEAR;
    if (!held && !near) return;
    event.stopPropagation();
    // Nor does it move the focus, select a word, tick a box or follow a link.
    event.preventDefault();
    if (event.type === 'pointerdown' || event.type === 'mousedown') {
      held = true;
      window.clearTimeout(timer);
    } else if (held) {
      window.clearTimeout(timer);
      timer = window.setTimeout(stop, LETTING_GO_MS);
    }
  };
  for (const type of types) window.addEventListener(type, hold, true);
  timer = window.setTimeout(stop, SECOND_PRESS_MS);
}
