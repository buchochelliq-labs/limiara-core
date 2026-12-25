import {useEffect, useRef, type RefObject} from 'react';

const focusable = 'a[href], button:not([disabled])';

/**
 * A page over the whole screen with the phone's map in it: it takes focus,
 * keeps Tab inside, goes back on Escape, holds the page under it still, and
 * says when the app is in front again, to a page that asks. Focus goes back
 * to where it was.
 */
export function useMapLayer(layerRef: RefObject<HTMLElement | null>, onBack: () => void, onShown?: () => void): void {
  const latest = useRef({onBack, onShown});
  latest.current = {onBack, onShown};
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const layer = layerRef.current;
    layer?.focus();
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const onKey = (event: KeyboardEvent) => {
      const at = document.activeElement;
      // A dialog over the map has the keys.
      if (!layer || (at !== document.body && at !== null && !layer.contains(at))) return;
      if (event.key === 'Escape') { event.preventDefault(); latest.current.onBack(); return; }
      if (event.key !== 'Tab') return;
      const items = Array.from(layer.querySelectorAll<HTMLElement>(focusable));
      const head = items[0];
      const tail = items[items.length - 1];
      if (!head || !tail) { event.preventDefault(); return; }
      if (!layer.contains(at)) { event.preventDefault(); (event.shiftKey ? tail : head).focus(); }
      else if (event.shiftKey && (at === head || at === layer)) { event.preventDefault(); tail.focus(); }
      else if (!event.shiftKey && at === tail) { event.preventDefault(); head.focus(); }
    };
    const onVisible = () => { if (document.visibilityState === 'visible') latest.current.onShown?.(); };
    document.addEventListener('keydown', onKey);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('visibilitychange', onVisible);
      document.body.style.overflow = previousOverflow;
      if (opener?.isConnected) opener.focus();
    };
  }, [layerRef]);
}
