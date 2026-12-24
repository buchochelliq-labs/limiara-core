import {useCallback, useEffect, useId, useMemo, useRef, useState, type ReactNode, type RefObject} from 'react';
import {Trash} from '@phosphor-icons/react';
import {Alert, Button, EmptyState, Select, Skeleton, TextField} from '../components/ui';
import {useResponsiveFormFactor} from '../hooks/useResponsiveFormFactor';
import {quote, useT} from '../i18n';
import {ObjectTile} from '../shell/ObjectIcon';
import {ObjectsApiError, RECYCLE_BIN_RETENTION_DAYS, type ObjectsClient} from './api';
import {isRestorable, readBin, restoreAll, restoreSteps, type BinQuery, type BinRow, type BinSort, type BinType, type RestoreResult} from './bin';
import {recycleBinRoute} from './binRoute';
import {describeLookupRestore, failed, type Load} from './ObjectPages';

type Navigate = (route: string, options?: {replace?: boolean}) => void;
type Translate = ReturnType<typeof useT>;

/** Rows a page asks for; Show more asks for as many again. */
const PAGE = 50;
/** How long typing rests before the search starts. */
const SEARCH_AFTER_MS = 300;

type Shown = {rows: BinRow[]; nextCursor: string | null; /** A search still looking through the bin. */ searching: boolean};
type Filters = {search: string; mine: boolean; sort: BinSort};
const noFilters: Filters = {search: '', mine: false, sort: '-deleted_at'};

/** Why a record was not restored, and what the member can do, as far as the answer says. */
function restoreProblem(t: Translate, reason: unknown, record: string, featureOff: boolean): ReactNode {
  const name = quote(record);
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

/** What a restore did, in one sentence or two: how many, and what became of links to them. */
function restoreOutcome(t: Translate, result: RestoreResult): ReactNode {
  const {restored, failures, links} = result;
  const only = restored.length === 1 && failures.length === 0 ? restored[0] : undefined;
  if (only) return <>{t.rich('recycle_bin.restored', {name: quote(only.name)})}{describeLookupRestore(t, links)}</>;
  return <>
    {failures.length > 0 ? t('recycle_bin.restored_some', {restored: restored.length, failed: failures.length}) : t('recycle_bin.restored_many', {count: restored.length})}
    {links && links.restored > 0 && ` ${t('recycle_bin.links_restored_many', {count: links.restored})}`}
    {links && links.skipped > 0 && ` ${t('recycle_bin.links_skipped', {count: links.skipped})}`}
  </>;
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

/** The bin on a phone. Selecting turns each row that can be restored into a checkbox with the whole row as its label. */
function BinList({rows, memberId, iconOf, selecting, selected, busy, problems, announce, onPick, onRestore}: RowsProps) {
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
      {selecting && isRestorable(row)
        ? <label className="bin-row__content"><input type="checkbox" className="bin-row__check" checked={selected.has(row.id)} aria-disabled={busy || undefined} aria-describedby={problems.has(row.id) ? `${id}-problem-${row.id}` : undefined} onChange={event => onPick(row, event.target.checked)} />{text(row)}</label>
        : <div className="bin-row__content">{selecting ? <span className="bin-row__check" aria-hidden="true" /> : <ObjectTile item={{icon: iconOf(row.object)}} />}{text(row)}{!selecting && <RowButton row={row} busy={busy} onRestore={onRestore} />}</div>}
      <Problem id={id} row={row} problems={problems} announce={announce} />
    </li>)}
  </ul>;
}

/** The bin on a wide screen: the same rows as a table. */
function BinTable({rows, memberId, iconOf, selecting, selected, busy, problems, announce, onPick, onRestore}: RowsProps) {
  const t = useT();
  const id = useId();
  const deletedBy = useDeletedBy(memberId);
  return <div className="object-table-wrap">
    <table className="object-table bin-table">
      <caption className="sr-only">{t('recycle_bin.records')}</caption>
      <thead><tr>
        {selecting && <th scope="col"><span className="sr-only">{t('recycle_bin.select')}</span></th>}
        <th scope="col">{t('recycle_bin.column_name')}</th><th scope="col">{t('recycle_bin.type')}</th><th scope="col">{t('recycle_bin.deleted_by')}</th><th scope="col">{t('recycle_bin.column_kept')}</th>
        {!selecting && <th scope="col"><span className="sr-only">{t('common.actions')}</span></th>}
      </tr></thead>
      <tbody>{rows.map(row => <tr key={row.id} data-bin-row={row.id} tabIndex={-1} data-selected={selecting && selected.has(row.id) ? '' : undefined}>
        {selecting && <td>{isRestorable(row) && <input type="checkbox" className="bin-row__check" aria-label={t.accessibleName('recycle_bin.select_name', {name: row.name})} aria-describedby={problems.has(row.id) ? `${id}-problem-${row.id}` : undefined} checked={selected.has(row.id)} aria-disabled={busy || undefined} onChange={event => onPick(row, event.target.checked)} />}</td>}
        <th scope="row"><span className="bin-table__name"><ObjectTile item={{icon: iconOf(row.object)}} size="small" /><span className="bin-row__text"><bdi>{row.name}</bdi><Linked row={row} /><Belongs row={row} /></span></span>
          <Problem id={id} row={row} problems={problems} announce={announce} /></th>
        <td><bdi>{row.label}</bdi></td>
        <td><bdi>{deletedBy(row)}</bdi></td>
        <td>{keptText(t, row)}</td>
        {!selecting && <td><RowButton row={row} busy={busy} onRestore={onRestore} /></td>}
      </tr>)}</tbody>
    </table>
  </div>;
}

/**
 * The workspace's one recycle bin (ADR 0056): every deleted record of every
 * object that the member may see, to search, filter and restore. The type is
 * the address's (`?type={object}`), so each object's list links to its own.
 */
export function RecycleBinPage({client, memberId, type, onDevice = false, iconOf = () => 'cube', ownPages = [], onNavigate, headingRef}: {
  client: ObjectsClient;
  memberId: string;
  /** The object to show, by API name; every object without one. */
  type?: string;
  /** A synced device: it shows what it holds, and its restores wait for a sync. */
  onDevice?: boolean;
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
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<ReactNode>(null);
  const [problems, setProblems] = useState<{of: ReadonlyMap<string, ReactNode>; announce: boolean}>({of: new Map(), announce: false});
  /** What a list that loaded again after a filter says to a screen reader. */
  const [said, setSaid] = useState('');
  /** Where focus goes once the list is drawn: a row, the heading, or a button of the toolbar. */
  const [focus, setFocus] = useState<{on: 'row'; id: string} | {on: 'heading' | 'select' | 'all'} | null>(null);

  const query = useMemo<BinQuery>(() => ({...(type !== undefined ? {type} : {}), ...(filters.search ? {search: filters.search} : {}), ...(filters.mine ? {mine: true} : {}), sort: filters.sort, limit: PAGE}), [type, filters]);
  const filtering = type !== undefined || filters.search !== '' || filters.mine;
  const changed = filtering || filters.sort !== noFilters.sort || typed !== '';
  const reading = useRef<AbortController | null>(null);
  const asked = useRef(false);

  useEffect(() => {
    if (typed.trim() === filters.search) return;
    const timer = window.setTimeout(() => setFilters(value => ({...value, search: typed.trim()})), SEARCH_AFTER_MS);
    return () => window.clearTimeout(timer);
  }, [typed, filters.search]);

  useEffect(() => {
    const controller = new AbortController();
    reading.current = controller;
    setLoad({status: 'loading'});
    setMore('idle');
    setSelecting(false);
    setSelected(new Set());
    setProblems({of: new Map(), announce: false});
    const announce = asked.current;
    asked.current = true;
    if (announce) { setNotice(null); setSaid(''); }
    readBin(client, query, PAGE, controller.signal, rows => {
      if (!controller.signal.aborted) setLoad({status: 'ready', value: {rows, nextCursor: null, searching: true}});
    }).then(value => {
      if (controller.signal.aborted) return;
      setLoad({status: 'ready', value: {...value, searching: false}});
      if (announce) setSaid(value.rows.length === 0 ? t(value.nextCursor ? 'recycle_bin.none_yet' : filtering ? 'recycle_bin.none_title' : 'recycle_bin.empty_title') : t('recycle_bin.shown', {count: value.rows.length}));
    }, reason => { if (!controller.signal.aborted) setLoad(failed(reason)); });
    return () => controller.abort();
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

  const rows = useMemo(() => load.status === 'ready' ? load.value.rows : [], [load]);
  const chosen = useMemo(() => rows.filter(row => selected.has(row.id)), [rows, selected]);
  const steps = useMemo(() => restoreSteps(chosen, rows), [chosen, rows]);

  useEffect(() => {
    if (!focus) return;
    const element = focus.on === 'row' ? [...page.current?.querySelectorAll<HTMLElement>('[data-bin-row]') ?? []].find(item => item.dataset.binRow === focus.id)
      : focus.on === 'heading' ? heading.current : page.current?.querySelector<HTMLElement>(`[data-bin-${focus.on}]`);
    const target = focus.on === 'row' ? element?.querySelector<HTMLElement>('button, input') ?? element : element;
    (target ?? heading.current)?.focus();
    setFocus(null);
  }, [focus, heading]);

  const clear = () => {
    setTyped('');
    setFilters(noFilters);
    if (type !== undefined) onNavigate(recycleBinRoute(), {replace: true});
  };

  const showMore = async () => {
    if (load.status !== 'ready' || !load.value.nextCursor || more === 'loading') return;
    const controller = reading.current;
    const before = load.value;
    setMore('loading');
    try {
      const next = await readBin(client, {...query, cursor: load.value.nextCursor}, PAGE, controller?.signal);
      const known = new Set(before.rows.map(row => row.id));
      const added = next.rows.filter(row => !known.has(row.id));
      const all = [...before.rows, ...added];
      setLoad({status: 'ready', value: {rows: all, nextCursor: next.nextCursor, searching: false}});
      setMore('idle');
      setSaid(t('recycle_bin.shown', {count: all.length}));
      if (added[0]) setFocus({on: 'row', id: added[0].id});
    } catch {
      if (!controller?.signal.aborted) setMore('failed');
    }
  };

  const restore = useCallback(async (picked: readonly BinRow[], several: boolean) => {
    if (busy || picked.length === 0) return;
    const controller = reading.current;
    const order = rows.map(row => row.id);
    setBusy(true);
    setNotice(null);
    setProblems({of: new Map(), announce: false});
    const result = await restoreAll(client, restoreSteps(picked, rows));
    const gone = new Set(result.restored.map(step => step.id));
    let left: Shown = {rows: rows.filter(row => !gone.has(row.id)), nextCursor: load.status === 'ready' ? load.value.nextCursor : null, searching: false};
    // The list again, as far as it was shown: a restore can free other records, and a refusal can mean that one changed.
    const cannot = Symbol('unread');
    const read = controller?.signal.aborted ? cannot : await readBin(client, query, Math.max(rows.length, PAGE), controller?.signal).catch(() => cannot);
    if (typeof read !== 'symbol') left = {...read, searching: false};
    setBusy(false);
    // Only what is still worth saying once the member asked for another list.
    if (result.restored.length > 0 || several) setNotice(restoreOutcome(t, result));
    if (controller?.signal.aborted) return;
    setTypesAttempt(value => value + 1);
    const why = new Map<string, ReactNode[]>();
    for (const {step, reason} of result.failures) {
      const featureOff = rows.some(row => row.id === step.id && row.keptReason === 'feature_off');
      for (const row of step.rows) why.set(row, [...why.get(row) ?? [], <span key={step.id} className="bin-row__why">{restoreProblem(t, reason, step.name, featureOff)}</span>]);
    }
    setProblems({of: why, announce: !several});
    setLoad({status: 'ready', value: left});
    const here = new Set(left.rows.map(row => row.id));
    const still = picked.filter(row => why.has(row.id) && here.has(row.id));
    setSelected(new Set(several ? still.map(row => row.id) : []));
    setSelecting(several && still.length > 0);
    const [first] = still;
    if (first) { setFocus({on: 'row', id: first.id}); return; }
    // The next row that is still there, else the last one before; the heading when none is left.
    const at = Math.max(...picked.map(row => order.indexOf(row.id)));
    const next = order.slice(at + 1).find(id => here.has(id)) ?? order.slice(0, at).reverse().find(id => here.has(id)) ?? left.rows[0]?.id;
    setFocus(next === undefined ? {on: 'heading'} : {on: 'row', id: next});
  }, [busy, rows, load, client, query, t]);

  const pick = (row: BinRow, picked: boolean) => {
    if (busy) return;
    setSelected(value => { const next = new Set(value); if (picked) next.add(row.id); else next.delete(row.id); return next; });
  };

  const ready = load.status === 'ready' ? load.value : undefined;
  const showFilters = !selecting && (!compact || filtersOpen);
  const emptyBin = ready !== undefined && ready.rows.length === 0 && !ready.searching && !ready.nextCursor && !filtering;
  const extra = steps.length - chosen.length;
  const count = t(extra > 0 ? 'recycle_bin.selected_with' : 'recycle_bin.selected', {count: chosen.length, extra});
  const lost = [...problems.of].filter(([id]) => !rows.some(row => row.id === id));
  const list: RowsProps = {rows, memberId, iconOf, selecting, selected, busy, problems: problems.of, announce: problems.announce, onPick: pick, onRestore: row => void restore([row], false)};
  const unavailable = load.status === 'missing' && type !== undefined;

  return <div ref={page} className="content-canvas object-page bin-page" data-selecting={selecting ? '' : undefined}>
    <header className="page-header"><div>
      <h1 ref={heading} tabIndex={-1}>{t('recycle_bin.open')}</h1>
      {selecting ? <p>{count}</p> : !(compact && filtersOpen && !emptyBin) && <p>{t('recycle_bin.intro', {days: RECYCLE_BIN_RETENTION_DAYS})}</p>}
    </div></header>
    <div className="sr-only" role="status" aria-live="polite">{selecting ? count : said}</div>
    {!selecting && onDevice && <p className="object-page__hint">{t('recycle_bin.on_device')}</p>}
    {!selecting && ownPages.length > 0 && <p className="object-page__hint">{t.rich('recycle_bin.own_pages', {features: quote(t.intl.formatList(ownPages))})}</p>}
    <div role="status" aria-live="polite" className="bin-page__notice">{notice && <Alert variant="info" role={undefined} title={notice} />}</div>
    {lost.map(([id, text]) => <Alert key={id} variant="danger" title={text} />)}

    {selecting ? <div className="object-toolbar bin-toolbar">
      <Button type="button" variant="secondary" size="small" data-bin-all="" onClick={() => { if (!busy) setSelected(new Set(rows.filter(isRestorable).map(row => row.id))); }}>{t('recycle_bin.select_all')}</Button>
      <Button type="button" variant="quiet" size="small" onClick={() => { if (busy) return; setSelecting(false); setSelected(new Set()); setProblems({of: new Map(), announce: false}); setFocus({on: 'select'}); }}>{t('common.cancel')}</Button>
    </div> : !emptyBin && load.status !== 'denied' && <>
      <div className="object-toolbar bin-toolbar">
        {compact && <Button type="button" variant="secondary" size="small" aria-expanded={filtersOpen} aria-controls={filtersId} onClick={() => setFiltersOpen(value => !value)}>{t(filtersOpen ? 'objects.list.filters_hide' : changed ? 'objects.list.filters_in_use' : 'objects.list.filters')}</Button>}
        {(!compact || !filtersOpen) && rows.some(isRestorable) && <Button type="button" variant="secondary" size="small" data-bin-select="" aria-disabled={busy || undefined} onClick={() => { if (busy) return; setNotice(null); setProblems({of: new Map(), announce: false}); setSelecting(true); setFocus({on: 'all'}); }}>{t('recycle_bin.select')}</Button>}
        {(!compact || filtersOpen) && changed && <Button type="button" variant="quiet" size="small" onClick={clear}>{t('recycle_bin.clear')}</Button>}
      </div>
      <form id={filtersId} hidden={!showFilters} role="search" className="bin-filters" onSubmit={event => { event.preventDefault(); setFilters(value => ({...value, search: typed.trim()})); }}>
        <TextField type="search" label={t('recycle_bin.search')} value={typed} maxLength={100} autoComplete="off" onChange={event => setTyped(event.target.value)} />
        <Select label={t('recycle_bin.type')} value={type ?? ''} onChange={event => onNavigate(recycleBinRoute(event.target.value || undefined), {replace: true})}>
          <option value="">{t('recycle_bin.type_any')}</option>
          {!listed && <option value={type}>{typeLabel?.type === type ? typeLabel?.label : t('recycle_bin.type_chosen')}</option>}
          {types.map(item => <option key={item.object} value={item.object}>{item.label}</option>)}
        </Select>
        <Select label={t('recycle_bin.deleted_by')} value={filters.mine ? 'me' : ''} onChange={event => { const mine = event.target.value === 'me'; setFilters(value => ({...value, mine})); }}>
          <option value="">{t('recycle_bin.by_anyone')}</option>
          <option value="me">{t('recycle_bin.by_you')}</option>
        </Select>
        <Select label={t('recycle_bin.sort')} value={filters.sort} onChange={event => { const sort = event.target.value as BinSort; setFilters(value => ({...value, sort})); }}>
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
    {emptyBin && <EmptyState icon={<Trash aria-hidden="true" />} title={t('recycle_bin.empty_title')} description={t('recycle_bin.empty', {days: RECYCLE_BIN_RETENTION_DAYS})} />}
    {ready && ready.rows.length === 0 && !ready.searching && !ready.nextCursor && filtering && <EmptyState icon={<Trash aria-hidden="true" />} title={t('recycle_bin.none_title')} description={t('recycle_bin.none')} action={<Button variant="secondary" size="small" onClick={clear}>{t('recycle_bin.clear_all')}</Button>} />}
    {more === 'failed' && <Alert variant="danger" title={t('recycle_bin.failed')} />}
    {ready?.nextCursor && <div className="object-pager"><Button variant="secondary" aria-disabled={more === 'loading' || busy || undefined} onClick={() => { if (!busy) void showMore(); }}>{t(ready.rows.length === 0 ? 'recycle_bin.keep_looking' : 'recycle_bin.more')}</Button></div>}
    {selecting && <div className="bin-actions"><Button variant="primary" disabled={chosen.length === 0} aria-disabled={busy || undefined} aria-busy={busy || undefined} onClick={() => void restore(chosen, true)}>{t('recycle_bin.restore_count', {count: steps.length})}</Button></div>}
  </div>;
}
