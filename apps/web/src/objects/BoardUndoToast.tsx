import {useEffect, useRef, useState} from 'react';
import {ArrowCounterClockwise, CheckCircle} from '@phosphor-icons/react';
import {useT} from '../i18n';

/** How long Undo stays offered after a move. */
export const UNDO_MS = 6000;

type BoardUndoToastProps = {
  /** What the move did, as the member reads it. */
  message: string;
  busy: boolean;
  onUndo: () => void;
  /** The offer ran out. */
  onExpire: () => void;
};

/**
 * The message after a card moves, above the bottom of the screen, with
 * Undo for a few seconds. The time stops while the pointer is over it or
 * focus is in it, so nobody loses Undo while reaching for it (WCAG 2.2.1).
 * The board's own live region announces the move; this one is not live,
 * so it is not read twice.
 */
export function BoardUndoToast({message, busy, onUndo, onExpire}: BoardUndoToastProps) {
  const t = useT();
  const [held, setHeld] = useState({pointer: false, focus: false});
  const expire = useRef(onExpire);
  expire.current = onExpire;
  const paused = held.pointer || held.focus || busy;

  useEffect(() => {
    if (paused) return;
    const timer = window.setTimeout(() => expire.current(), UNDO_MS);
    return () => window.clearTimeout(timer);
  }, [paused, message]);

  return <div className="record-board__toast" onPointerEnter={() => setHeld(value => ({...value, pointer: true}))} onPointerLeave={() => setHeld(value => ({...value, pointer: false}))}
    onFocus={() => setHeld(value => ({...value, focus: true}))} onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setHeld(value => ({...value, focus: false})); }}>
    <CheckCircle className="record-board__toast-icon" aria-hidden="true" weight="fill" />
    <p className="record-board__toast-text">{message}</p>
    <button type="button" className="record-board__toast-undo" disabled={busy} aria-busy={busy || undefined} onClick={onUndo}>
      <ArrowCounterClockwise aria-hidden="true" weight="bold" />{t('board.undo')}
    </button>
  </div>;
}
