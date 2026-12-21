import {useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {DotsSixVertical} from '@phosphor-icons/react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useT} from '../i18n';
import {formatValue, ObjectsApiError, optionOutcome, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, type PicklistOption, type RecordListStatus} from './api';
import {BOARD_PAGE, boardColumns, canMoveCards, cardFieldsOf, columnTotal, movesThroughForm, placeCard, replaceCard, totalFieldOf, withValue, type BoardColumn, type BoardColumns} from './boardModel';
import {pageOf} from './boardGesture';
import {BoardMoveMenu} from './BoardMoveMenu';
import {BoardUndoToast} from './BoardUndoToast';
import {issueMessage} from './issues';
import {useBoardDrag} from './useBoardDrag';
import './RecordBoard.css';

export {BOARD_PAGE, boardColumns, boardFieldOf} from './boardModel';

/** A move that goes through the record form: a closing value, or one whose save needs more fields. */
export type BoardFormRequest = {
  record: ObjectRecord;
  option: PicklistOption;
  /** The form saved; the record as saved, whatever value the member left in the field. */
  onSaved: (saved: ObjectRecord) => void;
  onClose: () => void;
};

type RecordBoardProps = {
  client: ObjectsClient;
  object: ObjectDescription;
  field: ObjectField;
  search?: string;
  status?: Exclude<RecordListStatus, 'deleted'>;
  /** Opens a record. */
  onOpen: (record: ObjectRecord) => void;
  /**
   * Renders the record form for a move that needs it, with the value set
   * (ADR 0037 §2). Without it, every move saves straight away.
   */
  renderMoveForm?: (request: BoardFormRequest) => ReactNode;
};

type Pending = {record: ObjectRecord; from: string; option: PicklistOption};
type Problem = {text: string; details: string[]; form?: Pending; reload?: boolean};
type Moved = {record: ObjectRecord; from: string; to: string};

/**
 * The board view (ADR 0037 §3): one column per active value of a picklist,
 * the path field by default, each loading its records 25 at a time through
 * the list's equality filter, with a count and, when the object has a
 * currency field, the total of the cards loaded.
 *
 * A card moves by dragging it (a long press first on a touch screen, so
 * the columns still scroll) or through its Move control, which keyboard
 * and screen-reader users get too. Either saves an ordinary edit with the
 * record's version, so permissions, validation, sharing and audit apply; a
 * refusal or conflict puts the card back and says why. A closing value
 * opens the record form with the value set instead, as the record's path
 * does. After a move, Undo saves the previous value the same way for a few
 * seconds. On a phone the columns are a strip, one centred with its
 * neighbours peeking, and page dots.
 */
export function RecordBoard({client, object, field, search, status = 'active', onOpen, renderMoveForm}: RecordBoardProps) {
  const t = useT();
  const [showClosed, setShowClosed] = useState(false);
  const options = useMemo(() => boardColumns(field, showClosed), [field, showClosed]);
  const [columns, setColumns] = useState<BoardColumns>({});
  const columnsNow = useRef(columns);
  columnsNow.current = columns;
  const [attempt, setAttempt] = useState(0);
  const [moving, setMoving] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState('');
  const [problem, setProblem] = useState<Problem | null>(null);
  const [moreFailed, setMoreFailed] = useState(false);
  const [moved, setMoved] = useState<Moved | null>(null);
  const [form, setForm] = useState<Pending | null>(null);
  const [page, setPage] = useState(0);
  const strip = useRef<HTMLDivElement>(null);
  const total = useMemo(() => totalFieldOf(object), [object]);
  const cardFields = useMemo(() => cardFieldsOf(object, field, total), [object, field, total]);
  // Drag and the Move control are offered only to members who may change the field.
  const editable = canMoveCards(object, field);
  const labelOf = (value: string) => field.options.find(option => option.value === value)?.label ?? value;

  const load = (value: string, cursor: string | undefined, signal?: AbortSignal) =>
    client.listRecords(object.apiName, {filters: {[field.apiName]: value}, search: search || undefined, status: status === 'active' ? undefined : status, sort: 'name', direction: 'asc', cursor, limit: BOARD_PAGE}, signal);

  useEffect(() => {
    const controller = new AbortController();
    setColumns(Object.fromEntries(options.map(option => [option.value, {records: [], next: null, status: 'loading', more: false} satisfies BoardColumn])));
    for (const option of options) {
      load(option.value, undefined, controller.signal)
        .then(result => { if (!controller.signal.aborted) setColumns(current => ({...current, [option.value]: {records: result.records, next: result.nextCursor, status: 'ready', more: false}})); })
        .catch(() => { if (!controller.signal.aborted) setColumns(current => ({...current, [option.value]: {records: [], next: null, status: 'failed', more: false}})); });
    }
    return () => controller.abort();
    // `load` reads only the props listed here.
  }, [client, object.apiName, field.apiName, options, search, status, attempt]);

  const loadMore = async (value: string) => {
    const column = columns[value];
    if (!column?.next) return;
    setMoreFailed(false);
    setColumns(current => ({...current, [value]: {...column, more: true}}));
    try {
      const result = await load(value, column.next);
      setColumns(current => {
        // A card moved into this column may come back in a later page: keep one of each record.
        const shown = current[value]?.records ?? [];
        const ids = new Set(shown.map(record => record.id));
        return {...current, [value]: {records: [...shown, ...result.records.filter(record => !ids.has(record.id))], next: result.nextCursor, status: 'ready', more: false}};
      });
    } catch {
      setColumns(current => ({...current, [value]: {...column, more: false}}));
      setMoreFailed(true);
    }
  };

  const problemOf = (reason: unknown, record: ObjectRecord, to: string): Problem => {
    const values = {record: record.name, stage: labelOf(to)};
    if (reason instanceof ObjectsApiError) {
      if (reason.reason === 'conflict') return {text: t('board.problem.conflict', values), details: [], reload: true};
      if (reason.reason === 'invalid') return {text: t('board.problem.invalid', values), details: reason.issues.map(issue => issueMessage(issue, t)).filter(Boolean)};
      if (reason.reason === 'denied') return {text: t('board.problem.denied', values), details: []};
      return {text: t('board.problem.other', {...values, reason: reason.message}), details: []};
    }
    return {text: t('board.problem.other', {...values, reason: reason instanceof Error ? reason.message : ''}), details: []};
  };

  /** Saves `to` on the record as an ordinary edit with its version; the card moves at once and goes back if the save is refused. */
  const save = async (record: ObjectRecord, from: string, to: string, undoing: boolean) => {
    setProblem(null);
    const placed = placeCard(columnsNow.current, withValue(record, field, to), from, to);
    setColumns(placed.columns);
    setMoving(record.id);
    try {
      const saved = await client.updateRecord(object.apiName, record.id, record.version, {[field.apiName]: to});
      // An automation may have set another value in the same save: the card goes where the record is.
      const landed = typeof saved.values[field.apiName] === 'string' ? saved.values[field.apiName] as string : to;
      setColumns(current => {
        const updated = replaceCard(current, saved);
        return landed === to ? updated : placeCard(updated, saved, to, landed).columns;
      });
      if (undoing) {
        setMoved(null);
        setAnnouncement(t('board.undone', {record: record.name, stage: labelOf(landed)}));
      } else {
        setMoved({record: saved, from, to: landed});
        setAnnouncement(t('board.moved_undo_hint', {record: record.name, stage: labelOf(landed)}));
      }
    } catch (reason) {
      setColumns(current => placeCard(current, record, to, from, Math.max(0, placed.fromIndex)).columns);
      const found = problemOf(reason, record, to);
      const option = field.options.find(item => item.value === to);
      // A save that needs other values goes on in the form, with the value set.
      const withForm = reason instanceof ObjectsApiError && reason.reason === 'invalid' && renderMoveForm && option ? {...found, form: {record, from, option}} : found;
      setProblem(withForm);
      setAnnouncement(withForm.text);
      if (undoing) setMoved(null);
    } finally {
      setMoving(null);
    }
  };

  const requestMove = (record: ObjectRecord, from: string, to: string) => {
    const option = field.options.find(item => item.value === to);
    if (!option || from === to || moving) return;
    setMoved(null);
    if (movesThroughForm(option) && renderMoveForm) {
      setProblem(null);
      setForm({record, from, option});
      return;
    }
    void save(record, from, to, false);
  };

  const undo = () => {
    if (!moved || moving) return;
    void save(moved.record, moved.to, moved.from, true);
  };

  const {drag, ghostRef, cardHandlers} = useBoardDrag({
    enabled: editable && moving === null,
    scroller: strip,
    onStart: lifted => setAnnouncement(t('board.drag_started', {record: lifted.record.name})),
    onDrop: requestMove,
    onCancel: lifted => setAnnouncement(t('board.drag_cancelled', {record: lifted.record.name, stage: labelOf(lifted.from)})),
  });

  const showColumn = (index: number) => {
    const scroller = strip.current;
    const target = scroller?.children[index];
    const reduced = typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    // Scrolls the strip only, never the page around it, to centre the column.
    if (scroller && target instanceof HTMLElement) scroller.scrollTo?.({left: target.offsetLeft - (scroller.clientWidth - target.offsetWidth) / 2, behavior: reduced ? 'auto' : 'smooth'});
    setPage(index);
  };

  const formSaved = (pending: Pending, saved: ObjectRecord) => {
    const landed = typeof saved.values[field.apiName] === 'string' ? saved.values[field.apiName] as string : pending.from;
    setColumns(current => placeCard(replaceCard(current, saved), saved, pending.from, landed).columns);
    setForm(null);
    if (landed !== pending.from) {
      setMoved({record: saved, from: pending.from, to: landed});
      setAnnouncement(t('board.moved_undo_hint', {record: saved.name, stage: labelOf(landed)}));
    }
  };

  return <section className="record-board" aria-label={t.accessibleName('board.label', {records: object.pluralLabel, field: field.label})}>
    <div className="record-board__toolbar">
      <label className="object-checkbox"><input type="checkbox" checked={showClosed} onChange={event => setShowClosed(event.target.checked)} />{t('board.show_closed')}</label>
    </div>
    <div className="sr-only" aria-live="polite">{announcement}</div>
    {problem && <Alert variant="danger" title={problem.text}>
      {problem.details.length > 0 && <ul>{problem.details.map(detail => <li key={detail}>{detail}</li>)}</ul>}
      {problem.form && <Button type="button" variant="secondary" aria-haspopup="dialog" onClick={() => { const pending = problem.form; setProblem(null); if (pending) setForm(pending); }}>{t('board.open_form', {record: problem.form.record.name})}</Button>}
      {problem.reload && <Button type="button" variant="secondary" onClick={() => { setProblem(null); setAttempt(value => value + 1); }}>{t('board.reload')}</Button>}
    </Alert>}
    {moreFailed && <Alert variant="danger" title={t('board.load_more_failed')} />}
    <div ref={strip} className="record-board__columns" data-dragging={drag ? '' : undefined}
      onScroll={event => { const element = event.currentTarget; setPage(pageOf(element.scrollLeft, element.scrollWidth, element.clientWidth, options.length)); }}>
      {options.map(option => {
        const column = columns[option.value];
        const headingId = `board-${object.keyPrefix}-${option.value}`.replace(/[^A-Za-z0-9_-]/g, '-');
        const target = drag !== null && drag.over === option.value && drag.from !== option.value;
        const sum = column?.status === 'ready' ? columnTotal(column.records, total) : null;
        const count = column?.status === 'ready' ? column.records.length : null;
        return <section key={option.value} className="record-board__column" data-board-column={option.value} data-outcome={optionOutcome(option)} data-drop-target={target ? '' : undefined} aria-labelledby={headingId}>
          <header className="record-board__header">
            <h3 id={headingId} className="record-board__heading">{option.label}{count !== null && <>
              <span className="record-board__count" aria-hidden="true">{`${count}${column?.next ? '+' : ''}`}</span>
              <span className="sr-only">{column?.next ? t('board.count_more', {count}) : t('board.count', {count})}</span>
            </>}</h3>
            {sum !== null && total && <p className="record-board__total"><span className="sr-only">{t('board.total', {field: total.label})}</span>{`${formatValue(total, sum, {})}${column?.next ? '+' : ''}`}</p>}
          </header>
          {column?.status === 'loading' && <Skeleton label={t.accessibleName('board.loading_column', {stage: option.label})} lines={2} />}
          {column?.status === 'failed' && <div className="record-board__failed"><p>{t('board.column_failed')}</p><Button size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>}
          {column?.status === 'ready' && <ol className="record-board__cards">
            {target && <li className="record-board__drop" aria-hidden="true">{t('board.drop_here', {stage: option.label})}</li>}
            {column.records.length === 0 && !target && <li className="record-board__empty">{t('board.empty')}</li>}
            {column.records.map(record => {
              const source = drag?.record.id === record.id;
              return <li key={record.id} className="record-board__card" data-draggable={editable ? '' : undefined} data-source={source ? '' : undefined}
                aria-busy={moving === record.id || undefined} style={source ? {minHeight: drag.height} : undefined}
                {...(editable ? cardHandlers(record, option.value) : {})}>
                <CardBody record={record} fields={cardFields} total={total} onOpen={() => onOpen(record)} />
                {editable && <div className="record-board__card-foot">
                  <BoardMoveMenu record={record} field={field} from={option.value} disabled={moving !== null} onMove={to => requestMove(record, option.value, to)} />
                  <span className="record-board__grip" aria-hidden="true"><DotsSixVertical weight="bold" /></span>
                </div>}
              </li>;
            })}
          </ol>}
          {column?.next && <Button size="small" variant="quiet" disabled={column.more} aria-busy={column.more || undefined} onClick={() => void loadMore(option.value)}>{t('board.load_more')}</Button>}
        </section>;
      })}
    </div>
    {options.length > 1 && <div className="record-board__pages" role="group" aria-label={t.accessibleName('board.pages')}>
      {options.map((option, index) => <button key={option.value} type="button" className="record-board__page" aria-label={t.accessibleName('board.page', {stage: option.label})} aria-current={page === index ? 'true' : undefined} onClick={() => showColumn(index)}><span aria-hidden="true" /></button>)}
    </div>}
    {drag && <div ref={ghostRef} className="record-board__ghost" aria-hidden="true" style={{width: drag.width}}>
      <div className="record-board__card record-board__ghost-card"><CardBody record={drag.record} fields={cardFields} total={total} /></div>
    </div>}
    {moved && <BoardUndoToast message={t('board.moved_toast', {record: moved.record.name, stage: labelOf(moved.to)})} busy={moving !== null} onUndo={undo} onExpire={() => setMoved(null)} />}
    {form && renderMoveForm?.({record: form.record, option: form.option, onSaved: saved => formSaved(form, saved), onClose: () => setForm(null)})}
  </section>;
}

/** A card's name, amount and fields; the lifted copy has no button. */
function CardBody({record, fields, total, onOpen}: {record: ObjectRecord; fields: ObjectField[]; total: ObjectField | undefined; onOpen?: () => void}) {
  const amount = total ? formatValue(total, record.values[total.apiName], record.related) : '';
  return <>
    <div className="record-board__card-top">
      {onOpen ? <button type="button" className="record-board__open" onClick={onOpen}>{record.name}</button> : <span className="record-board__open">{record.name}</span>}
      {amount && total && <span className="record-board__amount"><span className="sr-only">{`${total.label}: `}</span>{amount}</span>}
    </div>
    {fields.length > 0 && <dl className="record-board__fields">
      {fields.map(item => {
        const text = formatValue(item, record.values[item.apiName], record.related);
        return text ? <div key={item.apiName}><dt>{item.label}</dt><dd>{text}</dd></div> : null;
      })}
    </dl>}
  </>;
}
