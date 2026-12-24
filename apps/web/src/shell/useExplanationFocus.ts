import {useEffect, useRef} from 'react';

/**
 * Keyboard focus around an explanation that takes a switch's place: to the
 * explanation's heading when it opens (the heading needs `tabIndex={-1}`),
 * and to the switch when it closes, however it closed. Without it focus is
 * lost with the button that was pressed.
 */
export function useExplanationFocus(open: boolean) {
  const headingRef = useRef<HTMLHeadingElement>(null);
  const switchRef = useRef<HTMLButtonElement>(null);
  const wasOpen = useRef(false);
  useEffect(() => {
    if (open) headingRef.current?.focus();
    else if (wasOpen.current) switchRef.current?.focus();
    wasOpen.current = open;
  }, [open]);
  return {headingRef, switchRef};
}
