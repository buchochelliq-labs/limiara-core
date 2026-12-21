import {useEffect, useId, useRef, useState, type KeyboardEvent} from 'react';
import {ArrowsLeftRight} from '@phosphor-icons/react';
import {useT} from '../i18n';
import type {ObjectField, ObjectRecord} from './api';
import {moveTargets, movesThroughForm} from './boardModel';

type BoardMoveMenuProps = {
  record: ObjectRecord;
  field: ObjectField;
  /** The column the card is in. */
  from: string;
  disabled: boolean;
  onMove: (to: string) => void;
};

/**
 * A card's "Move" control (ADR 0037 §3): the way to move a card without
 * dragging, for keyboard, switch and screen-reader users and anyone who
 * prefers it. A disclosure that opens inside the card, so it is never
 * clipped by the scrolling columns: the other open values, then the closing
 * ones, which open the record form. Arrow keys move between the choices and
 * Escape closes it, back on its button.
 */
export function BoardMoveMenu({record, field, from, disabled, onMove}: BoardMoveMenuProps) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const targets = moveTargets(field, from);

  useEffect(() => {
    if (open) list.current?.querySelector<HTMLButtonElement>('button')?.focus();
  }, [open]);

  const close = () => {
    setOpen(false);
    button.current?.focus();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp' && event.key !== 'Home' && event.key !== 'End') return;
    const items = [...(list.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
    if (items.length === 0) return;
    event.preventDefault();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1
      : event.key === 'ArrowDown' ? (at + 1) % items.length : (at - 1 + items.length) % items.length;
    items[next]?.focus();
  };

  const choose = (to: string) => {
    setOpen(false);
    button.current?.focus();
    onMove(to);
  };

  if (targets.open.length === 0 && targets.closing.length === 0) return null;

  return <div className="record-board__move" data-board-no-drag="" onBlur={event => {
    // Leaving the menu with Tab closes it.
    if (open && !event.currentTarget.contains(event.relatedTarget as Node | null)) setOpen(false);
  }}>
    <button ref={button} type="button" className="record-board__move-button" aria-expanded={open} aria-controls={id} disabled={disabled}
      aria-label={t.accessibleName('board.move.named', {record: record.name})} onClick={() => setOpen(value => !value)}>
      <ArrowsLeftRight aria-hidden="true" weight="bold" />{t('board.move.button')}
    </button>
    {open && <div ref={list} id={id} className="record-board__move-list" role="group" aria-label={t.accessibleName('board.move.menu', {record: record.name})} onKeyDown={onKeyDown}>
      {targets.open.map(option => <button key={option.value} type="button" className="record-board__move-option" onClick={() => choose(option.value)}>{option.label}</button>)}
      {targets.closing.length > 0 && <p className="record-board__move-heading" aria-hidden="true">{t('board.move.close_heading')}</p>}
      {targets.closing.map(option => <button key={option.value} type="button" className="record-board__move-option" data-outcome={option.outcome}
        aria-haspopup={movesThroughForm(option) ? 'dialog' : undefined} aria-label={t.accessibleName('board.move.close_as', {stage: option.label})} onClick={() => choose(option.value)}>{option.label}</button>)}
    </div>}
  </div>;
}
