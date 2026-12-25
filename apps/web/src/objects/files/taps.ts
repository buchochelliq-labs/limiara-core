import {useEffect, useLayoutEffect, useRef, useState, type RefObject} from 'react';
import {SECOND_PRESS_MS} from '../secondPress';

/**
 * Whether what is under a finger has been there long enough to be meant. A
 * button whose neighbour just took its place would otherwise get the second
 * of two taps. It starts as the component appears, and again with `restart`.
 */
export function useSettled() {
  const since = useRef(0);
  const [self] = useState(() => ({
    restart: () => { since.current = performance.now(); },
    settled: () => performance.now() - since.current >= SECOND_PRESS_MS,
  }));
  useLayoutEffect(self.restart, [self]);
  return self;
}

/**
 * Sends the focus to `home` when the button that was pressed has gone with
 * what it did, as it would otherwise be nowhere. Whoever acts sets the button.
 */
export function useFocusHome(home: RefObject<HTMLElement | null>): RefObject<Element | null> {
  const pressed = useRef<Element | null>(null);
  useEffect(() => {
    if (!pressed.current || pressed.current.isConnected) return;
    pressed.current = null;
    const at = document.activeElement;
    if (!at?.isConnected || at === document.body) home.current?.focus({preventScroll: true});
  });
  return pressed;
}
