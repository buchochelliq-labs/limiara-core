import {useEffect, useRef} from 'react';
import {Button} from '../components/ui';
import {quote, useT} from '../i18n';
import {optionOutcome, type ObjectDescription, type ObjectField, type ObjectRecord, type PicklistOption} from './api';

/** The object's path field, when it is one the member can read (ADR 0037 §2). */
export function pathFieldOf(object: ObjectDescription): ObjectField | undefined {
  if (!object.pathField) return undefined;
  const field = object.fields.find(item => item.apiName === object.pathField);
  return field && field.type === 'picklist' && field.access?.read !== false ? field : undefined;
}

/** The path's steps: active open options in order, then the closed ones. */
export function pathSteps(field: ObjectField, current: string | null): {open: PicklistOption[]; closed: PicklistOption[]} {
  // An inactive option stays visible while the record holds it.
  const shown = field.options.filter(option => option.active || option.value === current);
  return {
    open: shown.filter(option => optionOutcome(option) === 'open'),
    closed: shown.filter(option => optionOutcome(option) !== 'open'),
  };
}

type RecordPathProps = {
  object: ObjectDescription;
  field: ObjectField;
  record: ObjectRecord;
  /** Whether the member may change the field on this record. */
  canEdit: boolean;
  busy: boolean;
  /** Saves an open value straight away. */
  onMove: (value: string) => void;
  /** Opens the record form with a closing value preset, so rules that need more fields to close are met in one save. */
  onClose: (option: PicklistOption) => void;
};

/**
 * The path on a record page (ADR 0037 §2): the path field's open values as
 * steps, the current one marked, and its closing values after them. On a
 * phone it is a strip that scrolls to the current step.
 */
export function RecordPath({object, field, record, canEdit, busy, onMove, onClose}: RecordPathProps) {
  const t = useT();
  const raw = record.values[field.apiName];
  const current = typeof raw === 'string' && raw ? raw : null;
  const {open, closed} = pathSteps(field, current);
  const index = open.findIndex(option => option.value === current);
  const closedCurrent = closed.find(option => option.value === current);
  const next = closedCurrent ? undefined : open[index + 1];
  const editable = canEdit && field.access?.edit !== false;
  const currentRef = useRef<HTMLLIElement>(null);

  useEffect(() => {
    // Keeps the current step in view on a narrow screen; nothing moves when it already is.
    currentRef.current?.scrollIntoView?.({block: 'nearest', inline: 'center'});
  }, [current]);

  const status = () => {
    if (current === null) return t.rich('objects.path.none', {field: quote(field.label.toLowerCase())});
    const held = closedCurrent ?? open[index];
    const stage = quote(held?.label ?? current);
    const weight = typeof held?.weight === 'number' ? held.weight : null;
    if (closedCurrent) return weight === null ? t.rich('objects.path.closed', {stage}) : t.rich('objects.path.closed_weight', {stage, weight});
    return weight === null ? t.rich('common.label_value', {label: quote(field.label), value: stage}) : t.rich('objects.path.at_weight', {field: quote(field.label), stage, weight});
  };

  const step = (option: PicklistOption, position: number) => {
    const isCurrent = option.value === current;
    const complete = !closedCurrent && index > position;
    const label = option.label;
    return <li key={option.value} ref={isCurrent ? currentRef : undefined} aria-current={isCurrent ? 'step' : undefined} data-complete={complete || undefined}>
      {editable && !isCurrent
        ? <button type="button" className="record-path__step" aria-label={t.accessibleName('objects.path.move_to', {stage: label, field: field.label.toLowerCase()})} disabled={busy} onClick={() => onMove(option.value)}>{label}</button>
        : <span className="record-path__step">{label}{isCurrent && <span className="sr-only"> {t('objects.path.current')}</span>}</span>}
    </li>;
  };

  return <nav aria-label={t.accessibleName('objects.path.label', {object: object.label, field: field.label.toLowerCase()})} className="record-path">
    <ol className="record-path__steps">
      {open.map(step)}
      {closed.map(option => {
        const isCurrent = option.value === current;
        return <li key={option.value} ref={isCurrent ? currentRef : undefined} aria-current={isCurrent ? 'step' : undefined} data-outcome={optionOutcome(option)} className="record-path__closed">
          {editable && !isCurrent
            ? <button type="button" className="record-path__step" aria-haspopup="dialog" aria-label={t.accessibleName('objects.path.close_as', {stage: option.label})} disabled={busy} onClick={() => onClose(option)}>{option.label}</button>
            : <span className="record-path__step">{option.label}{isCurrent && <span className="sr-only"> {t('objects.path.current')}</span>}</span>}
        </li>;
      })}
    </ol>
    <div className="record-path__footer">
      <p className="record-path__status">{status()}</p>
      {editable && next && <Button type="button" size="small" disabled={busy} aria-busy={busy || undefined} onClick={() => onMove(next.value)}><span>{t.rich(current === null ? 'objects.path.start_at' : 'objects.path.mark_as', {stage: quote(next.label)})}</span></Button>}
    </div>
  </nav>;
}
