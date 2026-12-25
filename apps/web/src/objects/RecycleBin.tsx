import {Fragment, useEffect, useId, useMemo, useRef, useState, type ReactNode, type RefObject} from 'react';
import {Trash} from '@phosphor-icons/react';
import {Alert, Button, EmptyState, Select, Skeleton, TextField} from '../components/ui';
import {useResponsiveFormFactor} from '../hooks/useResponsiveFormFactor';
import {quote, useT} from '../i18n';
import {ObjectTile} from '../shell/ObjectIcon';
import {ObjectsApiError, RECYCLE_BIN_RETENTION_DAYS, type ObjectsClient} from './api';
import {ANSWER_MS, isInBin, isRestorable, isSeen, isUnsure, mayFinish, readBin, restoreSteps, type BinQuery, type BinRow, type BinSort, type BinType} from './bin';
import {recycleBinRoute} from './binRoute';
import {describeLookupRestore, failed, type Load} from './ObjectPages';
import {within} from '../shell/within';
import {afterSilence, previewAgain, previewRemoval, type BinToEmpty, type Removal} from './binRemoval';
import {askFailure, deletionOutcome, EmptyQuestion, emptyingOutcome, keptProblem, RemovalQuestion} from './removalWords';
import {createStay, type Deleted, type DeleteReport, type EmptyReport, type Failure, type Outcome, type Report, type RestoreReport, type Stay} from './stay';

type Navigate = (route: string, options?: {replace?: boolean}) => void;
type Translate = ReturnType<typeof useT>;

/** Rows a page asks for; Show more asks for as many again. */
const PAGE = 50;
/** How long typing rests before the search starts. */
const SEARCH_AFTER_MS = 300;

type Shown = {rows: BinRow[]; nextCursor: string | null; /** A search still looking through the bin. */ searching: boolean};
/** The list a run was started from. */
type Own = {client: ObjectsClient; query: BinQuery; rows: BinRow[]; searching: boolean; from: Element | null};
type Filters = {search: string; mine: boolean; sort: BinSort};
const noFilters: Filters = {search: '', mine: false, sort: '-deleted_at'};

/** Why a record was not restored, and what the member can do, as far as the answer says. */
function restoreProblem(t: Translate, {step, reason, doubt}: Failure, featureOff: boolean): ReactNode {
  const name = quote(step.name);
  if (doubt) return t.rich(doubt === 'there' ? 'recycle_bin.restore_pending' : 'recycle_bin.restore_unknown', {name});
  if (reason instanceof ObjectsApiError) {
    if (reason.code === 'records.duplicate_value') return t.rich('recycle_bin.restore_duplicate', {name});
    // The answer is the same whether what it belongs to is in the bin or
    // hidden with a feature turned off, so neither is said to be the case.
    if (reason.code === 'records.master_deleted') return t.rich(featureOff ? 'recycle_bin.restore_tied_feature' : 'recycle_bin.restore_tied', {name});
    if (reason.code === 'records.version_conflict') return t.rich('recycle_bin.restore_changed', {name});
    if (reason.reason === 'missing') return t.rich('recycle_bin.restore_gone', {name});
    if (reason.reason === 'denied') return t.rich('recycle_bin.restore_denied', {name});
  }
  return t.rich('recycle_bin.restore_failed', {name});
}

/**
 * What a restore did: how many came back, how many did not, and what became
 * of links to them. A record that only came along is not counted among the
 * failures when the record chosen failed with it.
 */
function restoreOutcome(t: Translate, result: Outcome, picked: readonly BinRow[]): ReactNode {
  const {restored, failures, gone, left, ended, archived, links} = result;
  const only = restored.length === 1 && failures.length + gone.length + left.length === 0 ? restored[0] : undefined;
  if (only) return <>{t.rich('recycle_bin.restored', {name: quote(only.name)})}{archived > 0 && ` ${t('recycle_bin.restored_archived')}`}{describeLookupRestore(t, links)}</>;
  const ids = new Set(picked.map(row => row.id));
  const own = [...failures.map(({step}) => step), ...left].some(step => ids.has(step.id));
  const counted = <Item extends {id: string}>(steps: Item[]) => steps.filter(step => !own || ids.has(step.id)).length;
  const doubted = (doubt: Failure['doubt']) => counted(failures.filter(failure => failure.doubt === doubt).map(({step}) => step));
  const refused = doubted(undefined);
  const pending = doubted('there');
  const unknown = doubted('unknown');
  const [one] = gone;
  const parts: ReactNode[] = [
    refused > 0 ? t('recycle_bin.restored_some', {restored: restored.length, failed: refused}) : restored.length > 0 && t('recycle_bin.restored_many', {count: restored.length}),
    one && gone.length === 1 ? t.rich('recycle_bin.restored_perhaps', {name: quote(one.name)}) : one && t('recycle_bin.restored_perhaps_many', {count: gone.length}),
    pending > 0 && t('recycle_bin.restore_pending_many', {count: pending}),
    unknown > 0 && t('recycle_bin.restore_unknown_many', {count: unknown}),
    ended && counted(left) > 0 && t(ended === 'signed_out' ? 'recycle_bin.restore_signed_out' : ended === 'another' ? 'recycle_bin.restore_another' : 'recycle_bin.restore_stopped', {count: counted(left)}),
    archived > 0 && t('recycle_bin.restored_archived_many', {count: archived}),
    links && links.restored > 0 && t('recycle_bin.links_restored_many', {count: links.restored}),
    links && links.skipped > 0 && t('recycle_bin.links_skipped', {count: links.skipped}),
  ];
  return <>{parts.filter(Boolean).map((part, index) => <Fragment key={index}>{index > 0 && ' '}{part}</Fragment>)}</>;
}

/** The day a record is kept until, or why there is none, where the member may know. */
function keptText(t: Translate, row: BinRow): string | null {
  if (row.keptUntil) return t.intl.formatDate(new Date(row.keptUntil), {day: 'numeric', month: 'long'});
  if (row.keptReason === 'no_removal_date') return t('recycle_bin.kept_no_date');
  if (row.keptReason === 'feature_off') return t('recycle_bin.kept_feature_off');
  return null;
}

/** What the record belongs to that keeps it from coming back alone. */
function Belongs({row}: {row: BinRow}) {
  const t = useT();
  if (row.belongsTo === null) return null;
  return <span className="bin-row__line">{row.belongsTo === 'unnamed' ? t('recycle_bin.belongs_unnamed') : t.rich('recycle_bin.belongs', {name: quote(row.belongsTo.name)})}</span>;
}

function Linked({row}: {row: BinRow}) {
  const t = useT();
  return row.linked > 0 ? <span className="bin-row__line">{t('recycle_bin.linked', {count: row.linked})}</span> : null;
}

/** Restore, or Restore both with the master named; none where the member may not. */
function RowButton({row, busy, onRestore}: {row: BinRow; busy: boolean; onRestore: (row: BinRow) => void}) {
  const t = useT();
  if (!isRestorable(row)) return null;
  const master = row.belongsTo === 'unnamed' ? null : row.belongsTo;
  // Not `disabled` while a restore runs: a disabled button would drop the focus it holds.
  return <Button size="small" variant="secondary" className="bin-row__button" aria-disabled={busy || undefined} onClick={() => onRestore(row)}
    aria-label={master ? t.accessibleName('recycle_bin.restore_both_name', {master: master.name, name: row.name}) : t.accessibleName('recycle_bin.restore_name', {name: row.name})}>{t(master ? 'recycle_bin.restore_both' : 'recycle_bin.restore')}</Button>;
}

type RowsProps = {
  rows: BinRow[];
  /** Whether a row can be chosen while selecting. */
  selectable: (row: BinRow) => boolean;
  memberId: string;
  iconOf: (object: string) => string | undefined;
  selecting: boolean;
  selected: ReadonlySet<string>;
  busy: boolean;
  problems: ReadonlyMap<string, ReactNode>;
  /** Whether a problem is announced as it appears; several are counted in the page's own message instead. */
  announce: boolean;
  onPick: (row: BinRow, picked: boolean) => void;
  onRestore: (row: BinRow) => void;
};

function useDeletedBy(memberId: string) {
  const t = useT();
  return (row: BinRow): 'you' | string | null => row.deletedBy?.id === memberId ? t('recycle_bin.by_you') : row.deletedBy?.name ?? null;
}

function Problem({id, row, problems, announce}: {id: string; row: BinRow; problems: RowsProps['problems']; announce: boolean}) {
  const problem = problems.get(row.id);
  return problem ? <Alert variant="danger" id={`${id}-problem-${row.id}`} className="bin-row__problem" role={announce ? 'alert' : undefined} title={problem} /> : null;
}

/** The bin on a phone. Selecting turns each row something can be done with into a checkbox with the whole row as its label. */
function BinList({rows, selectable, memberId, iconOf, selecting, selected, busy, problems, announce, onPick, onRestore}: RowsProps) {
  const t = useT();
  const id = useId();
  const text = (row: BinRow) => {
    const kept = keptText(t, row);
    const type = quote(row.label);
    return <span className="bin-row__text">
      <strong className="bin-row__name"><bdi>{row.name}</bdi></strong>
      <Linked row={row} />
      <span className="bin-row__line">{row.deletedBy?.id === memberId ? t.rich('recycle_bin.line_you', {type}) : row.deletedBy?.name ? t.rich('recycle_bin.line_by', {type, name: quote(row.deletedBy.name)}) : t.rich('recycle_bin.line', {type})}</span>
      <Belongs row={row} />
      {kept && <span className="bin-row__line">{row.keptUntil ? t.rich('recycle_bin.kept_until', {date: quote(kept)}) : kept}</span>}
    </span>;
  };
  return <ul className="bin-rows" aria-label={t('recycle_bin.records')}>
    {rows.map(row => <li key={row.id} data-bin-row={row.id} tabIndex={-1} className="bin-row" data-selected={selecting && selected.has(row.id) ? '' : undefined}>
      {selecting && selectable(row)
        ? <label className="bin-row__content"><input type="checkbox" className="bin-row__check" checked={selected.has(row.id)} aria-disabled={busy || undefined} aria-describedby={problems.has(row.id) ? `${id}-problem-${row.id}` : undefined} onChange={event => onPick(row, event.target.checked)} />{text(row)}</label>
        : <div className="bin-row__content">{selecting ? <span className="bin-row__check" aria-hidden="true" /> : <ObjectTile item={{icon: iconOf(row.object)}} />}<span className="bin-row__body">{text(row)}{!selecting && <RowButton row={row} busy={busy} onRestore={onRestore} />}</span></div>}
      <Problem id={id} row={row} problems={problems} announce={announce} />
    </li>)}
  </ul>;
}

/** The bin on a wide screen: the same rows as a table. */
function BinTable({rows, selectable, memberId, iconOf, selecting, selected, busy, problems, announce, onPick, onRestore}: RowsProps) {
  const t = useT();
  const id = useId();
  const deletedBy = useDeletedBy(memberId);
  // Name, type, deleted by and kept until, with a box before them or a button after.
  const columns = 5;
  return <div className="object-table-wrap">
    <table className="object-table bin-table">
      <caption className="sr-only">{t('recycle_bin.records')}</caption>
      <thead><tr>
        {selecting && <th scope="col"><span className="sr-only">{t('recycle_bin.select')}</span></th>}
        <th scope="col">{t('recycle_bin.column_name')}</th><th scope="col">{t('recycle_bin.type')}</th><th scope="col">{t('recycle_bin.deleted_by')}</th><th scope="col">{t('recycle_bin.column_kept')}</th>
        {!selecting && <th scope="col"><span className="sr-only">{t('common.actions')}</span></th>}
      </tr></thead>
      <tbody>{rows.map(row => <Fragment key={row.id}><tr data-bin-row={row.id} tabIndex={-1} data-selected={selecting && selected.has(row.id) ? '' : undefined}>
        {selecting && <td>{selectable(row) && <label className="bin-table__check"><input type="checkbox" className="bin-row__check" aria-label={t.accessibleName('recycle_bin.select_name', {name: row.name})} aria-describedby={problems.has(row.id) ? `${id}-problem-${row.id}` : undefined} checked={selected.has(row.id)} aria-disabled={busy || undefined} onChange={event => onPick(row, event.target.checked)} /></label>}</td>}
        <th scope="row"><span className="bin-table__name"><ObjectTile item={{icon: iconOf(row.object)}} size="small" /><span className="bin-row__text"><bdi>{row.name}</bdi><Linked row={row} /><Belongs row={row} /></span></span></th>
        <td><bdi>{row.label}</bdi></td>
        <td><bdi>{deletedBy(row)}</bdi></td>
        <td>{keptText(t, row)}</td>
        {!selecting && <td><RowButton row={row} busy={busy} onRestore={onRestore} /></td>}
      </tr>
      {problems.has(row.id) && <tr data-selected={selecting && selected.has(row.id) ? '' : undefined}><td colSpan={columns}><Problem id={id} row={row} problems={problems} announce={announce} /></td></tr>}
      </Fragment>)}</tbody>
    </table>
  </div>;
}

/**
 * The workspace's one recycle bin (ADR 0056): every deleted record of every
 * object that the member may see, to search, filter and restore, and for those
 * who may modify all records to delete for good. The type is
 * the address's (`?type={object}`), so each object's list links to its own.
 */
export function RecycleBinPage({client, memberId, type, onDevice = false, deviceOnly = false, canRemove = false, stay: given, iconOf = () => 'cube', ownPages = [], onNavigate, headingRef}: {
  client: ObjectsClient;
  memberId: string;
  /** The object to show, by API name; every object without one. */
  type?: string;
  /** A synced device: it shows what it holds, and its restores wait for a sync. */
  onDevice?: boolean;
  /** A workspace kept only on this device: its records go from a date each row shows, not after a number of days. */
  deviceOnly?: boolean;
  /** The member may delete for good and empty the bin (ADR 0056 §5); never on a synced device, whose server decides. */
  canRemove?: boolean;
  /** How long the member stays in the workspace: a restore goes on until then, also on other pages. */
  stay?: Stay;
  iconOf?: (object: string) => string | undefined;
  /** Features whose records are not on the object engine yet: they keep their deleted records themselves. */
  ownPages?: readonly string[];
  onNavigate: Navigate;
  headingRef?: RefObject<HTMLHeadingElement | null>;
}) {
  const t = useT();
  const compact = useResponsiveFormFactor() === 'compact';
  const ownHeading = useRef<HTMLHeadingElement>(null);
  const heading = headingRef ?? ownHeading;
  const page = useRef<HTMLDivElement>(null);
  const ownStay = useMemo(createStay, []);
  const stay = given ?? ownStay;
  const filtersId = useId();

  const [filters, setFilters] = useState<Filters>(noFilters);
  const [typed, setTyped] = useState('');
  const [filtersOpen, setFiltersOpen] = useState(type !== undefined);
  const [load, setLoad] = useState<Load<Shown>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [types, setTypes] = useState<BinType[]>([]);
  const [more, setMore] = useState<'idle' | 'loading' | 'failed'>('idle');
  const [selecting, setSelecting] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const removes = canRemove && !onDevice;
  /** What runs: the record a restore is at, or how many have gone, of how many. */
  const [running, setRunning] = useState<{kind: Report['kind']; stoppable: boolean; at: number; total: number; stopping: boolean; shown: 'no' | 'progress' | 'returned'} | null>(null);
  /** Counting what a deletion would take, before its question. */
  const [counting, setCounting] = useState<'delete' | 'empty' | null>(null);
  const busy = running !== null || counting !== null;
  const [question, setQuestion] = useState<({kind: 'delete'; asked: Removal} | {kind: 'empty'; asked: BinToEmpty}) & {again: boolean; opener: Element | null} | null>(null);
  const [notice, setNotice] = useState<ReactNode>(null);
  const [problems, setProblems] = useState<{of: ReadonlyMap<string, ReactNode>; announce: boolean}>({of: new Map(), announce: false});
  /** What a list that loaded again after a filter says to a screen reader. */
  const [said, setSaid] = useState('');
  /** Where focus goes once the list is drawn: a row, the heading, or a button of the toolbar. */
  const [focus, setFocus] = useState<{on: 'row'; id: string} | {on: 'heading' | 'select' | 'all'} | null>(null);
  /** What held the focus when that was asked for: it moves on only from there, or from nowhere. */
  const focusFrom = useRef<Element | null>(null);

  const query = useMemo<BinQuery>(() => ({...(type !== undefined ? {type} : {}), ...(filters.search ? {search: filters.search} : {}), ...(filters.mine ? {mine: true} : {}), sort: filters.sort, limit: PAGE}), [type, filters]);
  const filtering = type !== undefined || filters.search !== '' || filters.mine;
  const changed = filtering || filters.sort !== noFilters.sort || typed !== '';
  const asked = useRef(false);
  /** The read whose answer the list takes. A new one ends it, so that no late answer brings back what has changed since. */
  const reading = useRef<AbortController | null>(null);
  const begin = () => {
    reading.current?.abort();
    const controller = new AbortController();
    reading.current = controller;
    setMore('idle');
    return controller;
  };
  /** A restore or a deletion, from its start until its outcome is told: nothing else is started or selected meanwhile. */
  const working = useRef(false);
  /** Select was chosen while a search waited: the list it brings is the one to choose from. */
  const entering = useRef(false);

  /** What the last run said goes when the member turns to something else, never by itself. */
  const forget = () => {
    setNotice(null);
    setProblems({of: new Map(), announce: false});
    if (!working.current) stay.last = null;
  };

  useEffect(() => {
    if (typed.trim() === filters.search) return;
    const timer = window.setTimeout(() => setFilters(value => ({...value, search: typed.trim()})), SEARCH_AFTER_MS);
    return () => window.clearTimeout(timer);
  }, [typed, filters.search]);

  useEffect(() => {
    const controller = begin();
    setLoad({status: 'loading'});
    setSelecting(entering.current);
    entering.current = false;
    setSelected(new Set());
    const announce = asked.current;
    asked.current = true;
    setSaid('');
    readBin(client, query, PAGE, controller.signal, (rows, nextCursor) => {
      if (!controller.signal.aborted) setLoad({status: 'ready', value: {rows, nextCursor, searching: true}});
    }).then(value => {
      if (controller.signal.aborted) return;
      setLoad({status: 'ready', value: {...value, searching: false}});
      if (announce) setSaid(value.rows.length === 0 ? t(value.nextCursor ? 'recycle_bin.none_yet' : filtering ? 'recycle_bin.none_title' : 'recycle_bin.empty_title') : t('recycle_bin.shown', {count: value.rows.length}));
    }, reason => { if (!controller.signal.aborted) setLoad(failed(reason)); });
    return () => reading.current?.abort();
    // What is announced follows the query; a new language alone reads nothing again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, query, attempt]);

  const [typesAttempt, setTypesAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    // Without them the filter offers what the address names; the list itself says what went wrong.
    client.binTypes(controller.signal).then(value => { if (!controller.signal.aborted) setTypes(value); }, () => undefined);
    return () => controller.abort();
  }, [client, attempt, typesAttempt]);

  // A type with nothing in the bin is not among the types: its label is the object's own.
  const listed = type === undefined || types.some(item => item.object === type);
  const [typeLabel, setTypeLabel] = useState<{type: string; label: string} | null>(null);
  useEffect(() => {
    if (listed || type === undefined) return;
    const controller = new AbortController();
    client.describe(type, controller.signal).then(object => { if (!controller.signal.aborted) setTypeLabel({type, label: object.label}); }, () => undefined);
    return () => controller.abort();
  }, [client, type, listed]);

  // A name nobody can see would leave a row, a button and a message with nothing to say.
  const untitled = t('recycle_bin.untitled');
  const named = (row: BinRow): BinRow => {
    const seen = (name: string) => isSeen(name) ? name : untitled;
    return {...row, name: seen(row.name), belongsTo: row.belongsTo === null || row.belongsTo === 'unnamed' ? row.belongsTo : {...row.belongsTo, name: seen(row.belongsTo.name)}};
  };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const rows = useMemo(() => (load.status === 'ready' ? load.value.rows : []).map(named), [load, untitled]);
  const selectable = (row: BinRow) => removes || isRestorable(row);
  /** The page as last drawn, for work that began earlier. */
  const searchWaits = typed.trim() !== filters.search;
  const latest = useRef({client, query, load, t, searchWaits, filtering});
  useEffect(() => { latest.current = {client, query, load, t, searchWaits, filtering}; });
  const chosen = useMemo(() => rows.filter(row => selected.has(row.id)), [rows, selected]);
  const steps = useMemo(() => restoreSteps(chosen, rows), [chosen, rows]);

  useEffect(() => {
    if (!focus) return;
    setFocus(null);
    const active = document.activeElement;
    // Someone who went on elsewhere, typing perhaps, stays there.
    if (active && active !== document.body && active !== focusFrom.current) return;
    const element = focus.on === 'row' ? [...page.current?.querySelectorAll<HTMLElement>('[data-bin-row]') ?? []].find(item => item.dataset.binRow === focus.id)
      : focus.on === 'heading' ? heading.current : page.current?.querySelector<HTMLElement>(`[data-bin-${focus.on}]`);
    const target = focus.on === 'row' ? element?.querySelector<HTMLElement>('button, input') ?? element : element;
    (target ?? heading.current)?.focus();
  }, [focus, heading]);
  const moveFocus = (to: NonNullable<typeof focus>, from: Element | null = document.activeElement) => { focusFrom.current = from; setFocus(to); };

  const clear = () => {
    forget();
    setTyped('');
    setFilters(noFilters);
    if (type !== undefined) onNavigate(recycleBinRoute(), {replace: true});
  };

  const asking = useRef<AbortController | null>(null);
  const showMore = async () => {
    const controller = reading.current;
    if (working.current || !controller || asking.current === controller || load.status !== 'ready' || !load.value.nextCursor) return;
    const from = document.activeElement;
    asking.current = controller;
    setMore('loading');
    try {
      const next = await readBin(client, {...query, cursor: load.value.nextCursor}, PAGE, controller.signal);
      if (controller.signal.aborted) return;
      const shown = latest.current.load;
      const before = shown.status === 'ready' ? shown.value.rows : [];
      const known = new Set(before.map(row => row.id));
      const added = next.rows.filter(row => !known.has(row.id));
      setLoad({status: 'ready', value: {rows: [...before, ...added], nextCursor: next.nextCursor, searching: false}});
      setMore('idle');
      setSaid(t('recycle_bin.shown', {count: before.length + added.length}));
      if (added[0]) moveFocus({on: 'row', id: added[0].id}, from);
    } catch {
      if (!controller.signal.aborted) setMore('failed');
    } finally {
      if (asking.current === controller) asking.current = null;
    }
  };

  /** Failures without an answer, told apart by whether the bin still holds the record. */
  const settle = async ({result, names}: RestoreReport, inList: (id: string) => boolean | undefined, silent: boolean): Promise<Pick<Outcome, 'failures' | 'gone'>> => {
    const told: Pick<Outcome, 'failures' | 'gone'> = {failures: [], gone: []};
    let quiet = silent;
    const look = async (step: Failure['step']) => {
      if (quiet) return null;
      return within(ANSWER_MS, undefined, signal => isInBin(latest.current.client, {...step, name: names.get(step.id) ?? step.name}, signal)).catch(() => { quiet = true; return null; });
    };
    for (const failure of result.failures) {
      const {step, reason} = failure;
      const missing = reason instanceof ObjectsApiError && reason.reason === 'missing';
      if (!isUnsure(reason)) {
        if (missing && stay.doubtful.has(step.id)) told.gone.push(step);
        else told.failures.push(failure);
        continue;
      }
      stay.doubtful.add(step.id);
      const there = inList(step.id) ?? await look(step);
      if (there === false) told.gone.push(step);
      else if (there === null) told.failures.push({...failure, doubt: 'unknown'});
      else told.failures.push(mayFinish(reason) ? {...failure, doubt: 'there'} : failure);
    }
    return told;
  };

  /** Tells what a restore did; returns the rows it says something about. */
  const tellRestore = ({picked, several, featureOff}: RestoreReport, outcome: Outcome) => {
    const {t: say} = latest.current;
    if (several || outcome.restored.length > 0 || outcome.gone.length > 0 || outcome.ended) setNotice(restoreOutcome(say, outcome, picked));
    const why = new Map<string, ReactNode[]>();
    for (const failure of outcome.failures) {
      const {step} = failure;
      for (const row of step.rows) why.set(row, [...why.get(row) ?? [], <span key={step.id} className="bin-row__why">{restoreProblem(say, failure, featureOff.has(step.id))}</span>]);
    }
    setProblems({of: why, announce: !several});
    return why;
  };

  /**
   * After a restore: reads the list again where needed, and tells what was done.
   * `own` is the list the run was started from; there is none for a member
   * who came back to it.
   */
  const concludeRestore = async (report: RestoreReport, own?: Own) => {
    const {result, picked, several} = report;
    working.current = true;
    const restored = new Set(result.restored.map(step => step.id));
    const now = latest.current;
    // The list as it is now, not as it was when the run began.
    const shown = now.load.status === 'ready' ? now.load.value : null;
    const same = own !== undefined && now.query === own.query && now.client === own.client;
    const rest = (shown?.rows ?? []).filter(row => !restored.has(row.id));
    // Read again only what can have changed: another list was asked for, something was refused, or a record
    // that came back frees others.
    const again = !same || !shown || own.searching || shown.searching || result.failures.length > 0 || result.ended !== null
      || rest.some(row => row.belongsTo !== null) || own.rows.some(row => restored.has(row.id) && row.linked > 0)
      || (rest.length === 0 && shown.nextCursor !== null);
    let left: Shown | null = same && shown ? {...shown, rows: rest} : null;
    let read: Shown | null = null;
    let silent = false;
    const controller = again ? begin() : reading.current ?? begin();
    if (again) {
      try {
        read = {...await within(ANSWER_MS, controller.signal, signal => readBin(now.client, now.query, Math.max(shown?.rows.length ?? 0, PAGE), signal)), searching: false};
        left = read;
      } catch (reason) {
        silent = !controller.signal.aborted;
        // A list nobody has seen yet has nothing older to show.
        if (silent && !left && mounted.current) setLoad(failed(reason));
      }
    }
    // The whole list, as it was asked for when the record was in it, says that one is gone; another cannot.
    const outcome: Outcome = {...result, ...await settle(report, id => read?.rows.some(row => row.id === id) ? true : same && read?.nextCursor === null && own.rows.some(row => row.id === id) ? false : undefined, silent)};
    // Left meanwhile: it is told when the member is back.
    if (!mounted.current) return;
    report.outcome = outcome;
    working.current = false;
    setRunning(null);
    setTypesAttempt(value => value + 1);
    const why = tellRestore(report, outcome);
    // The member asked for yet another list meanwhile: that one is read after the restore, and is right.
    if (controller.signal.aborted) return;
    if (left) setLoad({status: 'ready', value: left});
    const here = new Set((left?.rows ?? []).map(row => row.id));
    const waiting = new Set(outcome.left.flatMap(step => step.rows));
    const still = same || !own ? picked.filter(row => (why.has(row.id) || waiting.has(row.id)) && here.has(row.id)) : [];
    // Selecting takes the filters away, so not from a member who is using them.
    const filtersInUse = latest.current.searchWaits || Boolean(document.activeElement?.closest('.bin-filters'));
    const select = several && still.length > 0 && !filtersInUse;
    setSelected(new Set(select ? still.map(row => row.id) : []));
    setSelecting(select);
    if (own) focusAfter(own, picked, still[0]?.id, here, left);
  };

  /** The next row that is still there, else the last one before; the heading when none is left. */
  const focusAfter = (own: Own, picked: readonly BinRow[], first: string | undefined, here: ReadonlySet<string>, left: Shown | null) => {
    const order = own.rows.map(row => row.id);
    const at = Math.max(...picked.map(row => order.indexOf(row.id)));
    const next = first ?? order.slice(at + 1).find(id => here.has(id)) ?? order.slice(0, at).reverse().find(id => here.has(id)) ?? left?.rows[0]?.id;
    moveFocus(next === undefined ? {on: 'heading'} : {on: 'row', id: next}, own.from);
  };

  const tellDeletion = (report: DeleteReport, outcome: Deleted) => {
    const {t: say} = latest.current;
    setNotice(deletionOutcome(say, report, outcome));
    // Their number is in the page's own message, and why with each.
    setProblems({of: new Map(outcome.kept.map(({row, code}) => [row.id, keptProblem(say, row, code)])), announce: false});
  };
  const tellEmptying = (report: EmptyReport, {now, listed}: NonNullable<EmptyReport['outcome']>) => {
    setNotice(emptyingOutcome(latest.current.t, report.result, now, listed));
    setProblems({of: new Map(), announce: false});
  };

  /** Reads the list again after records went for good. Where it cannot be read, it is what it had without `gone`; null when others of it may have gone too. */
  const readAfter = async (gone: ReadonlySet<string> | null, own?: Own) => {
    const now = latest.current;
    const shown = now.load.status === 'ready' ? now.load.value : null;
    let left: Shown | null = gone && own && shown && now.query === own.query && now.client === own.client ? {...shown, rows: shown.rows.filter(row => !gone.has(row.id)), searching: false} : null;
    const controller = begin();
    try {
      left = {...await within(ANSWER_MS, controller.signal, signal => readBin(now.client, now.query, Math.max(shown?.rows.length ?? 0, PAGE), signal)), searching: false};
    } catch (reason) {
      // A list nobody has seen yet has nothing older to show.
      if (!controller.signal.aborted && !left && mounted.current) setLoad(failed(reason));
    }
    return {left, controller};
  };

  const concludeDeletion = async (report: DeleteReport, own?: Own) => {
    const {asked: about, result} = report;
    working.current = true;
    // Linked records may have rows of their own, and an answer that never came or a lock may have followed the deletion.
    const others = result.deleted > result.gone.length || result.unanswered.length > 0 || result.ended === 'locked';
    const {left, controller} = await readAfter(others ? null : new Set(result.gone.map(row => row.id)), own);
    const silent = result.unanswered.length > 0 ? await afterSilence(latest.current.client, result.unanswered) : null;
    if (!mounted.current) return;
    for (const row of silent ? [...silent.there, ...silent.unknown] : []) stay.unsure.add(row.id);
    const kept = [...about.kept, ...result.kept, ...silent?.kept ?? []];
    const missing = kept.filter(({code}) => code === 'resource.unavailable').map(({row}) => row.id);
    const perhaps = missing.filter(id => stay.unsure.has(id)).length;
    const outcome: Deleted = {
      kept: kept.filter(({code}) => code !== 'resource.unavailable'),
      gone: missing.length - perhaps,
      perhaps: perhaps + (silent?.gone.length ?? 0),
      there: silent?.there.length ?? 0,
      unknown: silent?.unknown.length ?? 0,
    };
    report.outcome = outcome;
    working.current = false;
    setRunning(null);
    setTypesAttempt(value => value + 1);
    tellDeletion(report, outcome);
    if (controller.signal.aborted) return;
    if (left) setLoad({status: 'ready', value: left});
    const here = new Set((left?.rows ?? []).map(row => row.id));
    const still = new Set([...outcome.kept.map(({row}) => row), ...result.left, ...silent ? [...silent.there, ...silent.unknown] : []].map(row => row.id).filter(id => here.has(id)));
    const filtersInUse = latest.current.searchWaits || Boolean(document.activeElement?.closest('.bin-filters'));
    const select = still.size > 0 && !filtersInUse;
    setSelected(select ? still : new Set());
    setSelecting(select);
    if (!own) return;
    // More would go with these than the member was told: they are asked again, with the new number.
    const more = new Set(result.ended === null ? result.kept.filter(({code}) => code === 'recycle_bin.linked_changed').map(({row}) => row.id) : []);
    const askAgain = (left?.rows ?? []).filter(row => more.has(row.id)).map(row => ({row: named(row), linked: about.going.find(item => item.row.id === row.id)?.linked ?? 0}));
    focusAfter(own, [...about.going, ...about.kept].map(({row}) => row), own.rows.find(row => still.has(row.id))?.id, here, left);
    if (select && askAgain.length > 0) await askMore(askAgain);
  };

  const concludeEmptying = async (report: EmptyReport, own?: Own) => {
    working.current = true;
    const {result} = report;
    const {left, controller} = await readAfter(result.deleted > 0 || result.ended === 'unanswered' || result.ended === 'locked' ? null : new Set(), own);
    const now = await within(ANSWER_MS, undefined, signal => latest.current.client.binToEmpty(signal)).catch(() => null);
    if (!mounted.current) return;
    report.outcome = {now, listed: left !== null && left.rows.length > 0};
    working.current = false;
    setRunning(null);
    setTypesAttempt(value => value + 1);
    tellEmptying(report, report.outcome);
    if (controller.signal.aborted) return;
    if (left) setLoad({status: 'ready', value: left});
    if (!own) return;
    if (!left || left.rows.length === 0) moveFocus({on: 'heading'}, own.from);
    // It no longer held what the question said, so it is asked again, with the new number.
    if (result.ended === 'changed' && left && now && now.count > 0 && !latest.current.filtering && !latest.current.searchWaits) setQuestion({kind: 'empty', asked: now, again: true, opener: own.from});
  };

  const conclude = (report: Report, own?: Own) => report.kind === 'restore' ? concludeRestore(report, own) : report.kind === 'delete' ? concludeDeletion(report, own) : concludeEmptying(report, own);

  /** The count a question is asked with; the member may give it up. */
  const countingFor = useRef<AbortController | null>(null);
  useEffect(() => () => countingFor.current?.abort(), []);
  const countFor = async <Value,>(kind: 'delete' | 'empty', read: (signal: AbortSignal) => Promise<Value>, quiet = false): Promise<Value | null> => {
    const controller = new AbortController();
    countingFor.current = controller;
    working.current = true;
    setCounting(kind);
    try {
      return await read(controller.signal);
    } catch (reason) {
      if (!quiet && !controller.signal.aborted) setNotice(askFailure(latest.current.t, reason));
      return null;
    } finally {
      if (!controller.signal.aborted) { working.current = false; setCounting(null); }
    }
  };
  /** Nothing of it is worth waiting for once the member turns to something else. */
  const giveUpCounting = () => {
    if (!counting) return;
    countingFor.current?.abort();
    working.current = false;
    setCounting(null);
  };
  // Another list than the one that was asked about: neither the count nor its question is for it.
  useEffect(() => {
    giveUpCounting();
    setQuestion(null);
    // Only a change of the list, not of what is being counted.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, query, typed]);

  /** Asks whether `picked` go for good, once it is known what goes with them. */
  const askDelete = async (picked: readonly BinRow[]) => {
    if (working.current || stay.run || picked.length === 0) return;
    const opener = document.activeElement;
    forget();
    const removal = await countFor('delete', signal => previewRemoval(client, picked, signal));
    if (!removal || !mounted.current) return;
    if (removal.going.length > 0) { setQuestion({kind: 'delete', asked: removal, again: false, opener}); return; }
    // Nothing of it can go: that is told as a deletion of nothing.
    const report: DeleteReport = {kind: 'delete', asked: removal, result: {gone: [], deleted: 0, kept: [], unanswered: [], mayFinish: false, left: [], ended: null}};
    stay.last = report;
    await concludeDeletion(report, {client, query, rows, searching: false, from: opener});
  };
  /** Asks again about what stayed, `shown` with too low a number. What the deletion did stays told, whatever comes of this. */
  const askMore = async (shown: Removal['going']) => {
    const removal = await countFor('delete', signal => previewAgain(client, shown, signal), true);
    if (removal && mounted.current) setQuestion({kind: 'delete', asked: removal, again: true, opener: document.activeElement});
  };

  const askEmpty = async () => {
    if (working.current || stay.run) return;
    const opener = document.activeElement;
    forget();
    let listed = false;
    const found = await countFor('empty', async signal => {
      const counted = await within(ANSWER_MS, signal, ended => client.binToEmpty(ended));
      if (counted.count + counted.staying > 0) return counted;
      // Then the list most likely shows what is not there any more.
      const {left, controller} = await readAfter(null);
      if (left && !controller.signal.aborted && mounted.current) setLoad({status: 'ready', value: left});
      listed = left !== null && left.rows.length > 0;
      signal.throwIfAborted();
      return counted;
    });
    if (!found || !mounted.current) return;
    if (found.count > 0) setQuestion({kind: 'empty', asked: found, again: false, opener});
    else setNotice(emptyingOutcome(t, {deleted: 0, featureOff: 0, remaining: 0, ended: null, mayFinish: false}, found, listed));
  };

  /** Does what the member said yes to. */
  const confirmed = async () => {
    // The second of two quick yeses.
    if (!question || working.current) return;
    const own: Own = {client, query, rows, searching: false, from: question.opener};
    setQuestion(null);
    forget();
    working.current = true;
    setSaid('');
    // Whatever is being read now would show what goes.
    begin();
    if (load.status === 'ready' && load.value.searching) setLoad({status: 'ready', value: {...load.value, searching: false}});
    const run = question.kind === 'delete' ? stay.remove(client, question.asked) : stay.empty(client, question.asked);
    follow('progress');
    const report = await run.done;
    if (mounted.current) await conclude(report, own);
  };

  const restore = async (picked: readonly BinRow[], several: boolean) => {
    if (working.current || stay.run || picked.length === 0 || load.status !== 'ready') return;
    const own = {client, query, rows: load.value.rows, searching: load.value.searching, from: document.activeElement};
    const names = new Map(own.rows.flatMap(row => [[row.id, row.name] as const, ...(row.belongsTo !== null && row.belongsTo !== 'unnamed' ? [[row.belongsTo.id, row.belongsTo.name] as const] : [])]));
    const steps = restoreSteps(picked, rows);
    forget();
    working.current = true;
    setSaid('');
    // Whatever is being read now would show the records as deleted still.
    begin();
    if (own.searching) setLoad({status: 'ready', value: {...load.value, searching: false}});
    const run = stay.begin(client, steps, {picked, several, names, featureOff: new Set(rows.filter(row => row.keptReason === 'feature_off').map(row => row.id))});
    follow(several ? 'progress' : 'no');
    const report = await run.done;
    if (mounted.current) await conclude(report, own);
  };

  /** Shows how far the run is, until the page goes. */
  const following = useRef<() => void>(() => undefined);
  const follow = (shown: 'no' | 'progress' | 'returned') => {
    const {run} = stay;
    if (!run) return;
    const show = () => setRunning({kind: run.kind, stoppable: run.stoppable, at: run.at, total: run.total, stopping: run.stopping, shown});
    show();
    following.current();
    following.current = run.listen(show);
  };

  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    let here = true;
    const {run, last} = stay;
    // A run the member left: the page is as busy as when they left it, and then tells what it did.
    if (run) {
      working.current = true;
      follow('returned');
      void run.done.then(report => { if (here) void conclude(report); });
    } else if (last?.outcome) {
      if (last.kind === 'restore') tellRestore(last, last.outcome);
      else if (last.kind === 'delete') tellDeletion(last, last.outcome);
      else tellEmptying(last, last.outcome);
    } else if (last) {
      // After the list's own first read has begun, which this one replaces.
      void Promise.resolve().then(() => { if (here) void conclude(last); });
    }
    return () => { here = false; mounted.current = false; following.current(); };
    // Only what was going on when the page opened; a later run is the page's own.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stay]);

  const pick = (row: BinRow, picked: boolean) => {
    if (working.current) return;
    setSelected(value => { const next = new Set(value); if (picked) next.add(row.id); else next.delete(row.id); return next; });
  };

  const ready = load.status === 'ready' ? load.value : undefined;
  const showFilters = !selecting && (!compact || filtersOpen);
  const emptyBin = ready !== undefined && ready.rows.length === 0 && !ready.searching && !ready.nextCursor && !filtering;
  const restorable = chosen.filter(isRestorable);
  const still = t(running?.kind === 'restore' ? 'recycle_bin.still_running' : 'recycle_bin.still_deleting');
  const progress = (at: number, total: number) => t(running?.kind === 'restore' ? 'recycle_bin.restoring' : 'recycle_bin.deleting', {at, total});
  const extra = steps.length - restorable.length;
  const count = t(extra > 0 ? 'recycle_bin.selected_with' : 'recycle_bin.selected', {count: chosen.length, extra});
  // A reason whose row is not in the list is said above it, once there is a list to know.
  const lost = load.status === 'loading' || ready?.searching ? [] : [...problems.of].filter(([id]) => !rows.some(row => row.id === id));
  const search = () => setFilters(value => ({...value, search: typed.trim()}));
  const list: RowsProps = {rows, selectable, memberId, iconOf, selecting, selected, busy, problems: problems.of, announce: problems.announce, onPick: pick, onRestore: row => void restore([row], false)};
  const unavailable = load.status === 'missing' && type !== undefined;

  return <div ref={page} className="content-canvas object-page bin-page" data-selecting={selecting ? '' : undefined}>
    <header className="page-header"><div>
      <h1 ref={heading} tabIndex={-1}>{t('recycle_bin.open')}</h1>
      {selecting ? <p>{count}</p> : !(compact && filtersOpen && !emptyBin) && <p>{deviceOnly ? t('recycle_bin.intro_dates') : t('recycle_bin.intro', {days: RECYCLE_BIN_RETENTION_DAYS})}</p>}
    </div></header>
    <div className="sr-only" role="status" aria-live="polite">{running?.shown === 'returned' ? still : running?.shown === 'progress' ? progress(running.kind === 'restore' ? 1 : 0, running.total) : counting ? t('recycle_bin.remove_counting') : selecting ? count : said}</div>
    {!selecting && onDevice && <p className="object-page__hint">{t('recycle_bin.on_device')}</p>}
    {!selecting && ownPages.length > 0 && <p className="object-page__hint">{t.rich('recycle_bin.own_pages', {features: quote(t.intl.formatList(ownPages))})}</p>}
    {/* The outcome takes this place, so that a second tap on Stop finds nothing to press. */}
    {running && running.shown !== 'no' && <div className="bin-page__running">
      <p>{running.shown === 'returned' && `${still} `}{progress(running.at, running.total)}</p>
      {running.stoppable && <Button type="button" variant="secondary" size="small" aria-disabled={running.stopping || undefined} onClick={() => stay.run?.stop()}>{t(running.stopping ? 'recycle_bin.stopping' : 'recycle_bin.stop')}</Button>}
    </div>}
    <div role="status" aria-live="polite" className="bin-page__notice">{notice && <Alert variant="info" role={undefined} title={notice} />}</div>
    {lost.length > 0 && <div role="alert" className="bin-page__lost">{lost.map(([id, text]) => <Alert key={id} variant="danger" role={undefined} title={text} />)}</div>}

    {selecting ? <div className="object-toolbar bin-toolbar">
      <Button type="button" variant="secondary" size="small" data-bin-all="" aria-disabled={busy || undefined} onClick={() => { if (!busy) setSelected(new Set(rows.filter(selectable).map(row => row.id))); }}>{t('recycle_bin.select_all')}</Button>
      <Button type="button" variant="quiet" size="small" aria-disabled={running !== null || undefined} onClick={() => { giveUpCounting(); if (running) return; forget(); setSelecting(false); setSelected(new Set()); moveFocus({on: 'select'}); }}>{t('common.cancel')}</Button>
    </div> : !emptyBin && load.status !== 'denied' && <>
      <div className="object-toolbar bin-toolbar">
        {compact && <Button type="button" variant="secondary" size="small" aria-expanded={filtersOpen} aria-controls={filtersId} onClick={() => setFiltersOpen(value => !value)}>{t(filtersOpen ? 'objects.list.filters_hide' : changed ? 'objects.list.filters_in_use' : 'objects.list.filters')}</Button>}
        {(!compact || !filtersOpen) && rows.some(selectable) && <Button type="button" variant="secondary" size="small" data-bin-select="" aria-disabled={busy || undefined} onClick={() => { if (busy) return; forget(); if (typed.trim() !== filters.search) { entering.current = true; search(); } setSelecting(true); moveFocus({on: 'all'}); }}>{t('recycle_bin.select')}</Button>}
        {removes && !filtering && typed.trim() === '' && !(compact && filtersOpen) && rows.length > 0 && <Button type="button" variant="secondary" size="small" className="bin-toolbar__empty" aria-haspopup="dialog" aria-disabled={busy || undefined} aria-busy={counting === 'empty' || undefined} onClick={() => void askEmpty()}>{t('recycle_bin.empty_bin')}</Button>}
        {(!compact || filtersOpen) && changed && <Button type="button" variant="quiet" size="small" onClick={clear}>{t('recycle_bin.clear')}</Button>}
      </div>
      <form id={filtersId} hidden={!showFilters} role="search" className="bin-filters" onSubmit={event => { event.preventDefault(); search(); }}>
        <TextField type="search" label={t('recycle_bin.search')} value={typed} maxLength={100} autoComplete="off" onChange={event => { forget(); setTyped(event.target.value); }} />
        <Select label={t('recycle_bin.type')} value={type ?? ''} onChange={event => { forget(); onNavigate(recycleBinRoute(event.target.value || undefined), {replace: true}); }}>
          <option value="">{t('recycle_bin.type_any')}</option>
          {!listed && <option value={type}>{typeLabel?.type === type ? typeLabel?.label : t('recycle_bin.type_chosen')}</option>}
          {types.map(item => <option key={item.object} value={item.object}>{item.label}</option>)}
        </Select>
        <Select label={t('recycle_bin.deleted_by')} value={filters.mine ? 'me' : ''} onChange={event => { const mine = event.target.value === 'me'; forget(); setFilters(value => ({...value, mine})); }}>
          <option value="">{t('recycle_bin.by_anyone')}</option>
          <option value="me">{t('recycle_bin.by_you')}</option>
        </Select>
        <Select label={t('recycle_bin.sort')} value={filters.sort} onChange={event => { const sort = event.target.value as BinSort; forget(); setFilters(value => ({...value, sort})); }}>
          <option value="-deleted_at">{t('recycle_bin.sort_latest')}</option>
          <option value="deleted_at">{t('recycle_bin.sort_next')}</option>
          <option value="name">{t('recycle_bin.sort_name')}</option>
        </Select>
      </form>
    </>}

    {load.status === 'loading' && <Skeleton label={t('recycle_bin.loading')} lines={4} />}
    {load.status === 'denied' && <Alert variant="warning" title={t('objects.load.denied_title')}>{t('recycle_bin.denied')}</Alert>}
    {unavailable && <div className="object-page__state"><Alert variant="warning" title={t('recycle_bin.type_missing_title')}>{t('recycle_bin.type_missing')}</Alert><Button variant="secondary" onClick={clear}>{t('recycle_bin.clear_all')}</Button></div>}
    {(load.status === 'unavailable' || load.status === 'local' || (load.status === 'missing' && !unavailable)) && <div className="object-page__state"><Alert variant="danger" title={t('objects.load.failed_title')}>{t('recycle_bin.failed')}</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>}
    {ready && ready.rows.length > 0 && (compact ? <BinList {...list} /> : <BinTable {...list} />)}
    {ready && ready.rows.length === 0 && !ready.searching && ready.nextCursor && <p className="object-page__hint">{t('recycle_bin.none_yet')}</p>}
    {ready?.searching && <p className="object-page__hint" role="status">{t('recycle_bin.searching')}</p>}
    {emptyBin && <EmptyState icon={<Trash aria-hidden="true" />} title={t('recycle_bin.empty_title')} description={deviceOnly ? t('recycle_bin.empty_dates') : t('recycle_bin.empty', {days: RECYCLE_BIN_RETENTION_DAYS})} />}
    {ready && ready.rows.length === 0 && !ready.searching && !ready.nextCursor && filtering && <EmptyState icon={<Trash aria-hidden="true" />} title={t('recycle_bin.none_title')} description={t('recycle_bin.none')} action={<Button variant="secondary" size="small" onClick={clear}>{t('recycle_bin.clear_all')}</Button>} />}
    {more === 'failed' && <Alert variant="danger" title={t('recycle_bin.failed')} />}
    {ready?.nextCursor && !ready.searching && <div className="object-pager"><Button variant="secondary" aria-disabled={more === 'loading' || busy || undefined} onClick={() => void showMore()}>{t(ready.rows.length === 0 ? 'recycle_bin.keep_looking' : 'recycle_bin.more')}</Button></div>}
    {selecting && <div className="bin-actions"><Button variant="primary" disabled={restorable.length === 0} aria-disabled={busy || undefined} aria-busy={running?.kind === 'restore' || undefined} onClick={() => void restore(restorable, true)}>{t('recycle_bin.restore_count', {count: steps.length})}</Button>
      {removes && <Button variant="danger" disabled={chosen.length === 0} aria-haspopup="dialog" aria-disabled={busy || undefined} aria-busy={counting === 'delete' || running?.kind === 'delete' || undefined} onClick={() => void askDelete(chosen)}>{t('recycle_bin.remove')}</Button>}</div>}
    {question?.kind === 'delete' && <RemovalQuestion key="delete" asked={question.asked} again={question.again} opener={question.opener} onConfirm={() => void confirmed()} onCancel={() => setQuestion(null)} />}
    {question?.kind === 'empty' && <EmptyQuestion key="empty" asked={question.asked} again={question.again} opener={question.opener} onConfirm={() => void confirmed()} onCancel={() => setQuestion(null)} />}
  </div>;
}
