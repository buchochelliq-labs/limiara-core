import {useEffect, useRef, useState, type PointerEvent as ReactPointerEvent} from 'react';
import {CalendarBlank, CheckCircle, DotsThree, NavigationArrow, Phone, Trash} from '@phosphor-icons/react';
import {Alert, Badge, Button, Modal, TextField} from '../components/ui';
import {quote, useT} from '../i18n';
import {isMaskedValue} from './address';
import {RECYCLE_BIN_RETENTION_DAYS, formatValue, ObjectsApiError, optionOutcome, readableFields, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';
import {inputValue, parseDayKey, parseInstant, valueFromInput} from './calendarRange';
import {pathFieldOf} from './RecordPath';
import {movedEnd} from './calendarRange';
import {rowActionsFor, runsOnFullSwipe, type RowAction, type RowSide} from './rowActions';
import {ACTION_WIDTH, beginSwipe, endSwipe, moveSwipe, restingOffset, type SwipeLimits, type SwipeTracking} from './swipeGesture';

type Navigate = (route: string) => void;
type Translate = ReturnType<typeof useT>;

type RecordRowsProps = {
  client: ObjectsClient;
  object: ObjectDescription;
  records: ObjectRecord[];
  /** The record page's route for a record. */
  routeOf: (record: ObjectRecord) => string;
  onNavigate: Navigate;
  /** After a save or delete, with what to announce; the list loads again, so the page keeps the notice. */
  onChanged: (notice: string) => void;
  /** Opens the record form with a closing value preset, when a one-step completion needs more values. */
  onCloseWithForm: (record: ObjectRecord, field: ObjectField, value: string) => void;
};

type Open = {id: string; side: RowSide} | null;

/** What a refused write says to the member; validation details are the server's own. */
function problemOf(t: Translate, reason: unknown, name: string, deleting: boolean): string {
  if (reason instanceof ObjectsApiError) {
    if (reason.reason === 'conflict') return t('objects.rows.conflict', {name});
    if (deleting && reason.code === 'records.delete_restricted') return t('objects.rows.delete_restricted', {name});
    if (reason.reason === 'invalid') {
      const detail = reason.issues.map(issue => issue.detail).filter(Boolean).join(' ');
      if (detail) return detail;
    }
    if (reason.reason === 'denied') return t('objects.rows.denied', {name});
  }
  return t(deleting ? 'objects.rows.delete_failed' : 'objects.rows.save_failed', {name});
}

/** A row's second line: the first readable values, as text. */
function summaryOf(object: ObjectDescription, record: ObjectRecord, skip: string | undefined): string {
  return readableFields(object.fields)
    .filter(field => field.apiName !== skip && field.type !== 'long_text' && field.type !== 'boolean')
    .map(field => {
      const value = record.values[field.apiName];
      return isMaskedValue(value) ? '' : formatValue(field, value, record.related);
    })
    .filter(text => text !== '')
    .slice(0, 2)
    .join(' · ');
}

/**
 * A record list for phones (ADR 0041 §6): each row opens its record, and
 * swipes right for Call, Navigate and Done, or left for Reschedule and
 * Delete, as the object's metadata and the member's rights allow
 * (`rowActionsFor`). Every action is also in the row's ••• menu, so no one
 * has to swipe. One row is open at a time; a tap anywhere else closes it.
 */
export function RecordRows({client, object, records, routeOf, onNavigate, onChanged, onCloseWithForm}: RecordRowsProps) {
  const t = useT();
  const [open, setOpen] = useState<Open>(null);
  const [menu, setMenu] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<ObjectRecord | null>(null);
  const [rescheduling, setRescheduling] = useState<{record: ObjectRecord; field: ObjectField; end?: ObjectField} | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState('');
  const listRef = useRef<HTMLUListElement>(null);
  const path = pathFieldOf(object);

  // A tap outside the open row closes it; inside it, the row decides.
  useEffect(() => {
    if (!open) return;
    const onPointer = (event: PointerEvent) => {
      const row = listRef.current?.querySelector(`[data-row="${CSS.escape(open.id)}"]`);
      if (!row?.contains(event.target as Node)) setOpen(null);
    };
    document.addEventListener('pointerdown', onPointer);
    return () => document.removeEventListener('pointerdown', onPointer);
  }, [open]);

  const complete = async (record: ObjectRecord, action: Extract<RowAction, {kind: 'done'}>) => {
    setBusy(record.id);
    setError('');
    try {
      await client.updateRecord(object.apiName, record.id, record.version, {[action.field.apiName]: action.option.value});
      onChanged(t('objects.rows.done_saved', {name: record.name, value: action.option.label}));
    } catch (reason) {
      // A rule may need more values to close: the form opens with the value set, as the path's closing values do.
      if (reason instanceof ObjectsApiError && reason.reason === 'invalid') onCloseWithForm(record, action.field, action.option.value);
      else setError(problemOf(t, reason, record.name, false));
    } finally {
      setBusy(null);
    }
  };

  const remove = async (record: ObjectRecord) => {
    setBusy(record.id);
    setError('');
    try {
      await client.deleteRecord(object.apiName, record.id, record.version);
      setConfirming(null);
      onChanged(t('objects.rows.deleted', {name: record.name}));
    } catch (reason) {
      setConfirming(null);
      setError(problemOf(t, reason, record.name, true));
    } finally {
      setBusy(null);
    }
  };

  /** Runs a row action; links are followed by the browser itself. */
  const run = (record: ObjectRecord, action: RowAction) => {
    setOpen(null);
    setMenu(null);
    if (action.kind === 'done') void complete(record, action);
    else if (action.kind === 'reschedule') { setError(''); setRescheduling({record, field: action.field, end: action.end}); }
    else if (action.kind === 'delete') { setError(''); setConfirming(record); }
  };

  return <>
    {error && <Alert variant="danger" title={error} />}
    <ul ref={listRef} className="record-rows" aria-label={object.pluralLabel}>
      {records.map(record => {
        const actions = rowActionsFor(object, record);
        const current = path ? path.options.find(option => option.value === record.values[path.apiName]) : undefined;
        return <SwipeRow key={record.id} record={record} actions={actions} open={open?.id === record.id ? open.side : null} menuOpen={menu === record.id} busy={busy === record.id}
          href={routeOf(record)} summary={summaryOf(object, record, path?.apiName)}
          badge={current && <Badge variant={optionOutcome(current) === 'positive' ? 'success' : optionOutcome(current) === 'negative' ? 'danger' : 'neutral'}>{current.label}</Badge>}
          onOpenRecord={() => onNavigate(routeOf(record))}
          onOpenChange={side => { setMenu(null); setOpen(side ? {id: record.id, side} : null); }}
          onMenuChange={value => { setOpen(null); setMenu(value ? record.id : null); }}
          onRun={action => run(record, action)}>
          {confirming?.id === record.id && <div className="object-confirm record-row__confirm" role="alertdialog" aria-labelledby={`record-row-confirm-${record.id}`} aria-describedby={`record-row-confirm-help-${record.id}`}>
            <p><strong id={`record-row-confirm-${record.id}`}>{t.rich('objects.rows.delete_confirm', {name: quote(record.name)})}</strong> <span id={`record-row-confirm-help-${record.id}`}>{t('objects.rows.delete_help', {days: RECYCLE_BIN_RETENTION_DAYS})}</span></p>
            <div className="object-page__actions">
              <Button variant="danger" loading={busy === record.id} onClick={() => void remove(record)} autoFocus>{t('common.delete')}</Button>
              <Button variant="secondary" disabled={busy === record.id} onClick={() => setConfirming(null)}>{t('common.cancel')}</Button>
            </div>
          </div>}
        </SwipeRow>;
      })}
    </ul>
    {rescheduling && <RescheduleDialog record={rescheduling.record} field={rescheduling.field} onClose={() => setRescheduling(null)} onSave={async value => {
      const {record, field, end} = rescheduling;
      // The end moves by as much as the start, in the same save, so the record keeps its length.
      const ending = end ? movedEnd(field, record.values[field.apiName], value, record.values[end.apiName]) : undefined;
      try {
        await client.updateRecord(object.apiName, record.id, record.version, {[field.apiName]: value, ...(end && ending ? {[end.apiName]: ending} : {})});
        setRescheduling(null);
        onChanged(t('objects.rows.rescheduled', {name: record.name}));
        return '';
      } catch (reason) {
        return problemOf(t, reason, record.name, false);
      }
    }} />}
  </>;
}

/** Puts a deleted record back. */
export function RestoreButton({record, busy, onRestore}: {record: ObjectRecord; busy: boolean; onRestore: (record: ObjectRecord) => void}) {
  const t = useT();
  return <Button size="small" variant="secondary" disabled={busy} aria-label={t.accessibleName('recycle_bin.restore_name', {name: record.name})} onClick={() => onRestore(record)}>{t('recycle_bin.restore')}</Button>;
}

/** A recycle bin on a phone: the same rows, each with the day it was deleted and Restore in sight. A deleted record opens no page. */
export function DeletedRows({object, records, deletedOn, failure, busy, onRestore}: {object: ObjectDescription; records: ObjectRecord[]; deletedOn: (record: ObjectRecord) => string; failure: {id: string; text: React.ReactNode} | null; busy: boolean; onRestore: (record: ObjectRecord) => void}) {
  const t = useT();
  const none = () => undefined;
  return <ul className="record-rows" aria-label={t.accessibleName('recycle_bin.title', {objects: object.pluralLabel})}>
    {records.map(record => <SwipeRow key={record.id} record={record} actions={[]} open={null} menuOpen={false} busy={busy} summary={summaryOf(object, record, undefined)}
      detail={t('recycle_bin.deleted_on', {date: deletedOn(record)})} badge={record.archivedAt && <Badge variant="warning">{t('objects.archived')}</Badge>}
      button={<RestoreButton record={record} busy={busy} onRestore={onRestore} />} onOpenRecord={none} onOpenChange={none} onMenuChange={none} onRun={none}>
      {failure?.id === record.id && <Alert variant="danger" className="record-row__confirm" title={failure.text} />}
    </SwipeRow>)}
  </ul>;
}

type SwipeRowProps = {
  record: ObjectRecord;
  actions: RowAction[];
  open: RowSide | null;
  menuOpen: boolean;
  busy: boolean;
  /** The record's page; none for a deleted record. */
  href?: string;
  summary: string;
  /** A third line. */
  detail?: string;
  /** A button always in sight, in place of the ••• menu. */
  button?: React.ReactNode;
  badge: React.ReactNode;
  children?: React.ReactNode;
  onOpenRecord: () => void;
  onOpenChange: (side: RowSide | null) => void;
  onMenuChange: (open: boolean) => void;
  onRun: (action: RowAction) => void;
};

function actionIcon(action: RowAction) {
  switch (action.kind) {
    case 'call': return <Phone aria-hidden="true" weight="fill" />;
    case 'navigate': return <NavigationArrow aria-hidden="true" weight="fill" />;
    case 'done': return <CheckCircle aria-hidden="true" weight="fill" />;
    case 'reschedule': return <CalendarBlank aria-hidden="true" weight="fill" />;
    case 'delete': return <Trash aria-hidden="true" weight="fill" />;
  }
}

/** The short label on a revealed action; a completion shows its value's own label, which is plugin data shown as text. */
function actionLabel(t: Translate, action: RowAction): string {
  switch (action.kind) {
    case 'call': return t('objects.rows.call');
    case 'navigate': return t('objects.rows.navigate');
    case 'done': return action.option.label;
    case 'reschedule': return t('objects.rows.reschedule');
    case 'delete': return t('common.delete');
  }
}

/** The label of the same action in the ••• menu, which says what it does without the row beside it. */
function menuLabel(t: Translate, action: RowAction): string {
  switch (action.kind) {
    case 'call': return t('objects.rows.menu_call', {field: action.field.label});
    case 'navigate': return t('objects.rows.menu_navigate', {field: action.field.label});
    case 'done': return t('objects.rows.menu_done', {value: action.option.label});
    case 'reschedule': return t('objects.rows.menu_reschedule', {field: action.field.label});
    case 'delete': return t('common.delete');
  }
}

/** Links open as links do; a maps link in a new tab, as the record page's does. */
function linkProps(action: RowAction): React.AnchorHTMLAttributes<HTMLAnchorElement> | undefined {
  if (action.kind === 'call') return {href: action.href};
  if (action.kind === 'navigate') return {href: action.href, target: '_blank', rel: 'noopener noreferrer'};
  return undefined;
}

function SwipeRow({record, actions, open, menuOpen, busy, href, summary, detail, button, badge, children, onOpenRecord, onOpenChange, onMenuChange, onRun}: SwipeRowProps) {
  const t = useT();
  const leading = actions.filter(action => action.side === 'leading');
  const trailing = actions.filter(action => action.side === 'trailing');
  const contentRef = useRef<HTMLDivElement>(null);
  const firstLeadingRef = useRef<HTMLAnchorElement | null>(null);
  const moreRef = useRef<HTMLButtonElement>(null);
  const menuId = `record-row-menu-${record.id}`;
  const tracking = useRef<SwipeTracking | null>(null);
  const moved = useRef(false);
  const [drag, setDrag] = useState<number | null>(null);
  const limits = (): SwipeLimits => ({
    leading: leading.length * ACTION_WIDTH,
    trailing: trailing.length * ACTION_WIDTH,
    width: contentRef.current?.offsetWidth ?? 0,
    fullSwipe: leading[0] !== undefined && runsOnFullSwipe(leading[0]),
  });
  const offset = drag ?? restingOffset(open, limits());

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    // Every gesture starts unmoved, whether or not it can become a swipe.
    moved.current = false;
    if (actions.length === 0 || (event.pointerType === 'mouse' && event.button !== 0)) return;
    // The ••• button is a button, never the start of a swipe.
    if ((event.target as HTMLElement).closest('.record-row__more')) return;
    tracking.current = beginSwipe(event.clientX, event.clientY, restingOffset(open, limits()));
  };
  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    const state = tracking.current;
    if (!state) return;
    const next = moveSwipe(state, event.clientX, event.clientY, limits());
    if (next.phase === 'vertical') { tracking.current = null; return; }
    if (next.phase === 'horizontal') {
      if (state.phase === 'pending') {
        try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* the pointer is already gone */ }
      }
      moved.current = true;
      setDrag(next.offset);
    }
    tracking.current = next;
  };
  const onPointerUp = () => {
    const state = tracking.current;
    tracking.current = null;
    setDrag(null);
    if (!state) return;
    const end = endSwipe(state, limits(), open);
    if (end.full && leading[0]) {
      onOpenChange(null);
      // The link itself is followed, so it opens exactly as a tap on it would.
      firstLeadingRef.current?.click();
      return;
    }
    if (state.phase === 'horizontal') onOpenChange(end.open);
  };
  const onPointerCancel = () => {
    tracking.current = null;
    setDrag(null);
  };
  // The click a browser sends after a swipe is swallowed and leaves the row as the swipe left it.
  // A separate tap on an open row closes it; neither opens the record.
  const onClickCapture = (event: React.MouseEvent) => {
    if ((event.target as HTMLElement).closest('.record-row__more')) return;
    // A keyboard activation (no click count) never ends a swipe.
    const endsSwipe = moved.current && event.detail > 0;
    moved.current = false;
    if (!endsSwipe && !open) return;
    event.preventDefault();
    event.stopPropagation();
    if (!endsSwipe) onOpenChange(null);
  };

  const panel = (side: RowSide, list: RowAction[]) => {
    const shown = side === 'leading' ? offset > 0 : offset < 0;
    // Past the panel, on a full swipe, the first action widens with the row.
    const width = side === 'leading' && shown ? Math.max(offset, list.length * ACTION_WIDTH) : list.length * ACTION_WIDTH;
    return list.length > 0 && <div className={`record-row__actions record-row__actions--${side}`} style={{width, visibility: shown ? 'visible' : 'hidden'}}
      // The ••• menu offers the same actions to assistive technology and keyboards; these are for the finger.
      aria-hidden="true">
      {list.map((action, index) => {
        const link = linkProps(action);
        const className = `record-row__action record-row__action--${action.kind}`;
        const content = <>{actionIcon(action)}<span>{actionLabel(t, action)}</span></>;
        return link
          ? <a key={action.kind} ref={side === 'leading' && index === 0 ? firstLeadingRef : undefined} className={className} tabIndex={-1} {...link} onClick={() => onOpenChange(null)}>{content}</a>
          : <button key={action.kind} type="button" className={className} tabIndex={-1} disabled={busy} onClick={() => onRun(action)}>{content}</button>;
      })}
    </div>;
  };

  return <li className="record-row" data-row={record.id} data-open={open ?? undefined}>
    <div className="record-row__track">
      {panel('leading', leading)}
      {panel('trailing', trailing)}
      <div ref={contentRef} className="record-row__content" data-dragging={drag !== null || undefined} style={{transform: offset ? `translateX(${offset}px)` : undefined}}
        onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerUp} onPointerCancel={onPointerCancel} onClickCapture={onClickCapture}>
        <div className="record-row__text">
          {href === undefined
            ? <span className="record-row__name record-row__name--plain">{record.name}</span>
            : <a className="record-row__name" href={href} draggable={false} onClick={event => { event.preventDefault(); onOpenRecord(); }}>{record.name}</a>}
          {summary && <span className="record-row__summary">{summary}</span>}
          {detail && <span className="record-row__summary">{detail}</span>}
        </div>
        {badge && <span className="record-row__badge">{badge}</span>}
        {button && <div className="record-row__more">{button}</div>}
        {actions.length > 0 && <div className="record-row__more">
          <button ref={moreRef} type="button" className="ui-icon-button ui-icon-button--quiet record-row__more-button" aria-label={t('objects.rows.actions_for', {name: record.name})}
            aria-haspopup="menu" aria-expanded={menuOpen} aria-controls={menuOpen ? menuId : undefined}
            onClick={() => onMenuChange(!menuOpen)}
            onKeyDown={event => { if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); onMenuChange(true); } }}>
            <DotsThree aria-hidden="true" weight="bold" />
          </button>
        </div>}
      </div>
    </div>
    {/* Outside the sliding track, which clips, so the menu drops over the rows below. */}
    {menuOpen && <div className="record-row__menu-anchor"><RowMenu id={menuId} record={record} actions={actions} busy={busy} buttonRef={moreRef} onOpenChange={onMenuChange} onRun={onRun} /></div>}
    {children}
  </li>;
}

/** The row's ••• menu, while open: every swipe action, as menu items. Arrow keys, Home and End move; Escape and Tab close. */
function RowMenu({id, record, actions, busy, buttonRef, onOpenChange, onRun}: {id: string; record: ObjectRecord; actions: RowAction[]; busy: boolean; buttonRef: React.RefObject<HTMLButtonElement | null>; onOpenChange: (open: boolean) => void; onRun: (action: RowAction) => void}) {
  const t = useT();
  const menuRef = useRef<HTMLDivElement>(null);
  const items = () => Array.from(menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? []);
  const close = (focusButton = true) => {
    onOpenChange(false);
    if (focusButton) buttonRef.current?.focus();
  };

  // Opening moves focus to the first item; a press outside the menu closes it.
  useEffect(() => {
    items()[0]?.focus({preventScroll: true});
    const onPointer = (event: PointerEvent) => {
      const target = event.target as Node;
      if (menuRef.current?.contains(target) || buttonRef.current?.contains(target)) return;
      onOpenChange(false);
    };
    document.addEventListener('pointerdown', onPointer);
    return () => document.removeEventListener('pointerdown', onPointer);
  }, []);

  const onKey = (event: React.KeyboardEvent) => {
    const list = items();
    const index = list.indexOf(document.activeElement as HTMLElement);
    const move = (next: number) => { event.preventDefault(); list[(next + list.length) % list.length]?.focus(); };
    if (event.key === 'ArrowDown') move(index + 1);
    else if (event.key === 'ArrowUp') move(index - 1);
    else if (event.key === 'Home') move(0);
    else if (event.key === 'End') move(list.length - 1);
    else if (event.key === 'Escape') { event.preventDefault(); close(); }
    else if (event.key === 'Tab') close(false);
  };

  return <div ref={menuRef} id={id} className="record-row__menu" role="menu" aria-label={t('objects.rows.actions_for', {name: record.name})} onKeyDown={onKey}>
      {actions.map(action => {
        const link = linkProps(action);
        const content = <>{actionIcon(action)}<span>{menuLabel(t, action)}</span>{action.kind === 'navigate' && <span className="sr-only">{t('objects.rows.new_tab')}</span>}</>;
        return link
          ? <a key={action.kind} role="menuitem" tabIndex={-1} className="record-row__menu-item" {...link} onClick={() => onOpenChange(false)}>{content}</a>
          : <button key={action.kind} type="button" role="menuitem" tabIndex={-1} className={`record-row__menu-item${action.kind === 'delete' ? ' record-row__menu-item--danger' : ''}`} disabled={busy} onClick={() => onRun(action)}>{content}</button>;
      })}
  </div>;
}

/** Reschedule: the schedule field's date (and time), saved as one ordinary update with the record's version. */
function RescheduleDialog({record, field, onClose, onSave}: {record: ObjectRecord; field: ObjectField; onClose: () => void; onSave: (value: string) => Promise<string>}) {
  const t = useT();
  const raw = record.values[field.apiName];
  const at = typeof raw === 'string' ? (field.type === 'date' ? parseDayKey(raw.slice(0, 10)) : parseInstant(raw)) : undefined;
  const shown = at ? inputValue(field, {at}) : '';
  const [text, setText] = useState(shown);
  const [problem, setProblem] = useState('');
  const [saving, setSaving] = useState(false);
  const submit = async () => {
    const value = valueFromInput(field, text, at ? {at} : undefined);
    if (!value) { setProblem(t(field.type === 'date' ? 'objects.rows.enter_date' : 'objects.rows.enter_date_time')); return; }
    setSaving(true);
    setProblem('');
    const result = await onSave(value);
    if (result) { setProblem(result); setSaving(false); }
  };
  return <Modal title={t('objects.rows.reschedule_title', {name: record.name})} onClose={onClose} busy={saving}>
    <form className="object-form" onSubmit={event => { event.preventDefault(); void submit(); }}>
      {problem && <Alert variant="danger" title={problem} />}
      <TextField label={field.label} type={field.type === 'date' ? 'date' : 'datetime-local'} required value={text} onChange={event => setText(event.target.value)} />
      <div className="object-page__actions">
        <Button type="submit" loading={saving}>{t('objects.rows.reschedule')}</Button>
        <Button type="button" variant="secondary" disabled={saving} onClick={onClose}>{t('common.cancel')}</Button>
      </div>
    </form>
  </Modal>;
}
