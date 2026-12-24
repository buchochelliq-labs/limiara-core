import {Phone} from '@phosphor-icons/react';
import React, {Fragment, useEffect, useMemo, useRef, useState, type RefObject} from 'react';
import {Alert, Badge, Button, EmptyState, Modal, Select, Skeleton, TagInput, TextField} from '../components/ui';
import {formatRecordTimestamp} from '../plugin-ui/standard-fields/model';
import {engineNamed, formatValue, holdsReference, isReference, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient, optionOutcome, type PicklistOption, type QuickAction, type RecordLink, type RecordListStatus, type RecordPage, type RelatedList, type ValidationIssue, type LookupRestore, RECYCLE_BIN_RETENTION_DAYS, canCompleteAction, offeredOn, runsAsAction, canEditField, canReadField, canSetField, isShown, readableFields} from './api';
import {PreparedMessageNotice, usePreparedMessage} from './PreparedMessage';
import {SharingPanel} from './SharingPanel';
import {HistoryPanel} from './HistoryPanel';
import {ActivityTimeline} from './ActivityTimeline';
import {pathFieldOf, RecordPath} from './RecordPath';
import {RecordProgress} from './RecordProgress';
import {boardFieldOf, RecordBoard, type BoardFormRequest} from './RecordBoard';
import {preferenceKey, RecordCalendar, type PreferenceScope} from './RecordCalendar';
import {useResponsiveFormFactor} from '../hooks/useResponsiveFormFactor';
import {calendarFieldsOf} from './calendarRange';
import {BlockedDraft, CancelChoice, CreateDraftChooser, DraftMessages, DraftStatus, formatDraftTime, RestorePrompt} from '../drafts/components';
import {changedFields} from '../drafts/model';
import {createDraftsFor, editDraftFor, returnedDraftFor, useDraftList} from '../drafts/lists';
import {RecordConflictNotice} from '../conflicts/ConflictsPage';
import {ReturnedEditsNotice} from '../drafts/DraftsPage';
import {useDrafts} from '../drafts/runtime';
import {useFormDraft, type Restored} from '../drafts/useFormDraft';
import type {DraftDocument, DraftKey, DraftParent, StoredDraft} from '../drafts/types';
import {editableFields, splitTextListDraft, TEXT_LIST_MAX_CHARS, TEXT_LIST_MAX_VALUES, textListDraft, toApiValue, toDraftValue, withoutUnkeptAddressParts, type DraftValue} from './formValues';
import {AddressDisplay, AddressInput} from './AddressField';
import {GuidedCreateModal} from './GuidedCreate';
import {useGuidedCreate} from './guidedContext';
import {issueMessage} from './issues';
import {PhoneInput} from './PhoneInput';
import {RecordNotes} from './RecordNotes';
import {DeletedRows, RecordRows, RestoreButton} from './RecordRows';
import {quote, useT} from '../i18n';
import {telHref, useCallTarget} from './callTarget';
import {AddToContactsButton} from './contactExport';
import './objects.css';

export {editableFields, toApiValue, toDraftValue, type DraftValue} from './formValues';

type Navigate = (route: string) => void;

/** How often an open record page on a device reads the drafts again, as the conflict notice looks again. */
const DRAFTS_LOOK_AGAIN_MS = 60_000;

export type Load<T> = {status: 'loading'} | {status: 'ready'; value: T} | {status: 'missing'} | {status: 'denied'} | {status: 'local'} | {status: 'unavailable'};

export function failed(error: unknown): Load<never> {
  if (error instanceof ObjectsApiError && error.localUnavailable) return {status: 'local'};
  if (error instanceof ObjectsApiError && error.reason === 'missing') return {status: 'missing'};
  if (error instanceof ObjectsApiError && error.reason === 'denied') return {status: 'denied'};
  return {status: 'unavailable'};
}

export const objectRoute = (apiName: string) => `/o/${encodeURIComponent(apiName)}`;
/** An object's recycle bin. */
export const recycleBinRoute = (apiName: string) => `${objectRoute(apiName)}?view=recycle-bin`;
export const recordRoute = (apiName: string, id: string) => `${objectRoute(apiName)}/${encodeURIComponent(id)}`;

/** Describes an object once per page; every engine page starts here. */
export function useObject(client: ObjectsClient, apiName: string): [Load<ObjectDescription>, () => void] {
  const [load, setLoad] = useState<Load<ObjectDescription>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.describe(apiName, controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(error => { if (!controller.signal.aborted) setLoad(failed(error)); });
    return () => controller.abort();
  }, [client, apiName, attempt]);
  return [load, () => setAttempt(value => value + 1)];
}

function PageHeader({breadcrumb, title, headingRef, badge, children}: {breadcrumb: React.ReactNode; title: React.ReactNode; headingRef?: RefObject<HTMLHeadingElement | null>; badge?: React.ReactNode; children?: React.ReactNode}) {
  return <header className="page-header">
    <div><p className="page-header__breadcrumb">{breadcrumb}</p><h1 ref={headingRef} tabIndex={-1}>{title}</h1>{badge}</div>
    {children && <div className="object-page__actions">{children}</div>}
  </header>;
}

function LoadState({load, what, onRetry}: {load: Load<unknown>; what: 'object' | 'list' | 'record'; onRetry: () => void}) {
  const t = useT();
  if (load.status === 'loading') return <Skeleton label={t('objects.load.loading', {what})} lines={4} />;
  if (load.status === 'missing') return <Alert variant="warning" title={t('objects.load.missing_title', {what})}>{t('objects.load.missing')}</Alert>;
  if (load.status === 'denied') return <Alert variant="warning" title={t('objects.load.denied_title')}>{t('objects.load.denied', {what})}</Alert>;
  if (load.status === 'local') return <LocalUnavailable />;
  if (load.status === 'unavailable') return <div className="object-page__state"><Alert variant="danger" title={t('objects.load.failed_title')}>{t('objects.load.failed', {what})}</Alert><Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button></div>;
  return null;
}

/** What a page shows for something a local workspace does not serve. */
export function LocalUnavailable() {
  return <Alert variant="info" title="Not available in a local workspace">A local workspace keeps objects, records, history and search on this device. This needs a workspace on a server.</Alert>;
}

/** The recycle bin's retention, stated where its records are listed (ADR 0035 G2). */
export function RecycleBinNotice() {
  const t = useT();
  return <p className="object-page__hint">{t('recycle_bin.retention', {days: RECYCLE_BIN_RETENTION_DAYS})}</p>;
}

/** Tells the member what an undelete did with the links its deletion cleared on other records (ADR 0035 G3). */
export function describeLookupRestore(t: ReturnType<typeof useT>, lookups: LookupRestore | null): string {
  if (!lookups) return '';
  const restored = lookups.restored > 0 ? ` ${t('recycle_bin.links_restored', {count: lookups.restored})}` : '';
  const skipped = lookups.skipped > 0 ? ` ${t('recycle_bin.links_skipped', {count: lookups.skipped})}` : '';
  return `${restored}${skipped}`;
}

/** Why a record could not be restored, and what to do. */
function restoreProblem(t: ReturnType<typeof useT>, reason: unknown, record: string): React.ReactNode {
  const name = quote(record);
  if (reason instanceof ObjectsApiError) {
    if (reason.code === 'records.duplicate_value') return t.rich('recycle_bin.restore_duplicate', {name});
    if (reason.code === 'records.master_deleted') return t.rich('recycle_bin.restore_master', {name});
    if (reason.reason === 'conflict' || reason.reason === 'missing') return t.rich('objects.rows.conflict', {name});
    if (reason.reason === 'denied') return t.rich('objects.rows.denied', {name});
  }
  return t.rich('recycle_bin.restore_failed', {name});
}

/** Object home: the record list for one engine object. */
export function ObjectHome({client, apiName, onNavigate, headingRef, preferenceScope, requestedView, requestedBin = false}: {client: ObjectsClient; apiName: string; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>; preferenceScope?: PreferenceScope; requestedView?: ObjectView; requestedBin?: boolean}) {
  const [objectLoad, retryObject] = useObject(client, apiName);
  // New opens the object's guided create when the member is served one (ADR 0046 §1).
  const guided = useGuidedCreate(apiName);
  const [guiding, setGuiding] = useState(false);
  const [search, setSearch] = useState('');
  const [submitted, setSubmitted] = useState('');
  // An address may ask for the recycle bin (ADR 0055 §5).
  const [bin, setBin] = useState(requestedBin);
  useEffect(() => { setCursor(undefined); setBin(requestedBin); }, [requestedBin]);
  // Which live records the list shows; the recycle bin is its own view.
  const [shown, setShown] = useState<Exclude<RecordListStatus, 'deleted'>>('active');
  const [cursor, setCursor] = useState<string | undefined>();
  const [page, setPage] = useState<Load<RecordPage>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [notice, setNotice] = useState<React.ReactNode>('');
  // The New form, with the values a calendar slot starts it with.
  const [creating, setCreating] = useState<false | {presets?: Presets}>(false);
  // A completion from a list row that needs more values: the record form, with the closing value set.
  const [closingRow, setClosingRow] = useState<{record: ObjectRecord; field: ObjectField; value: string} | null>(null);
  const t = useT();
  const object = objectLoad.status === 'ready' ? objectLoad.value : undefined;
  // Table, board (ADR 0037 §3) or calendar (#357), remembered per object on this device.
  const boardField = object ? boardFieldOf(object) : undefined;
  const calendarFields = useMemo(() => object ? calendarFieldsOf(object) : [], [object]);
  const viewKey = preferenceKey('view', apiName, preferenceScope);
  // An app item may ask for a view (ADR 0041 §6); it is shown without changing the remembered choice.
  const [view, setView] = useState<ObjectView>(() => requestedView ?? storedView(viewKey));
  useEffect(() => setView(requestedView ?? storedView(viewKey)), [viewKey, requestedView]);
  const showBoard = view === 'board' && boardField !== undefined && !bin;
  const showCalendar = view === 'calendar' && calendarFields.length > 0 && !bin;
  const showTable = !showBoard && !showCalendar;
  const chooseView = (next: ObjectView) => {
    setView(next);
    rememberView(viewKey, next);
    // An address that asks for a view follows the choice, so an app item asking for another view
    // opens it again and a reload keeps what the member chose.
    if (requestedView !== undefined && next !== requestedView) onNavigate(`${objectRoute(apiName)}?view=${next === 'table' ? 'list' : next}`);
  };
  // On a phone, search and filters fold into one row with the view switch, so records start near the top;
  // the folded row says when a search or filter is in use.
  const compact = useResponsiveFormFactor() === 'compact';
  const [filtersOpen, setFiltersOpen] = useState(requestedBin);
  const filtering = submitted !== '' || shown !== 'active' || bin;
  const showFilters = !compact || filtersOpen;

  useEffect(() => {
    if (!object || !showTable) return;
    const controller = new AbortController();
    setPage({status: 'loading'});
    client.listRecords(object.apiName, {search: submitted || undefined, status: bin ? 'deleted' : shown === 'active' ? undefined : shown, sort: 'name', direction: 'asc', cursor, limit: 50}, controller.signal)
      .then(value => { if (!controller.signal.aborted) setPage({status: 'ready', value}); })
      .catch(error => { if (!controller.signal.aborted) setPage(failed(error)); });
    return () => controller.abort();
  }, [client, object, submitted, bin, shown, cursor, attempt, showTable]);

  useEffect(() => { if (object) document.title = `${object.pluralLabel} - Limiara`; }, [object]);

  // Fields the member cannot read are never listed (G5).
  const columns = useMemo(() => object ? readableFields(object.fields).slice(0, 4) : [], [object]);
  const [restoring, setRestoring] = useState<string | null>(null);
  /** Why a record was not restored, said at its row: the top of the page may be out of sight. */
  const [restoreFailure, setRestoreFailure] = useState<{id: string; text: React.ReactNode} | null>(null);
  const deletedOn = (record: ObjectRecord) => t.intl.formatDate(new Date(record.deletedAt ?? record.updatedAt), {dateStyle: 'medium'});
  const restore = async (record: ObjectRecord) => {
    if (!object) return;
    setRestoring(record.id);
    setRestoreFailure(null);
    setNotice('');
    try {
      const restored = await client.undeleteRecord(object.apiName, record.id, record.version);
      setNotice(<>{t.rich('recycle_bin.restored', {name: quote(record.name)})}{describeLookupRestore(t, restored.lookupsRestored)}</>);
      setAttempt(value => value + 1);
    } catch (error) {
      setRestoreFailure({id: record.id, text: restoreProblem(t, error, record.name)});
    } finally {
      setRestoring(null);
    }
  };

  if (!object) return <div className="content-canvas object-page"><PageHeader breadcrumb="Objects" title="Records" headingRef={headingRef} /><LoadState load={objectLoad} what="object" onRetry={retryObject} /></div>;

  const searchLabel = t('objects.list.search_label', {objects: object.pluralLabel.toLowerCase()});
  const viewSwitch = (boardField || calendarFields.length > 0) && !bin && <div className="object-view-switch" role="group" aria-label="View">
        <Button type="button" size="small" variant={showTable ? 'secondary' : 'quiet'} aria-pressed={showTable} onClick={() => chooseView('table')}>Table</Button>
        {boardField && <Button type="button" size="small" variant={showBoard ? 'secondary' : 'quiet'} aria-pressed={showBoard} onClick={() => chooseView('board')}>Board</Button>}
        {calendarFields.length > 0 && <Button type="button" size="small" variant={showCalendar ? 'secondary' : 'quiet'} aria-pressed={showCalendar} onClick={() => chooseView('calendar')}>Calendar</Button>}
      </div>;

  return <div className="content-canvas object-page">
    <PageHeader breadcrumb={t.rich('objects.breadcrumb', {object: quote(object.label)})} title={bin ? t.rich('recycle_bin.title', {objects: quote(object.pluralLabel)}) : object.pluralLabel} headingRef={headingRef}>
      {object.access.create && !bin && <Button aria-haspopup="dialog" onClick={() => guided ? setGuiding(true) : setCreating({})}>{guided ? guided.label : `New ${object.label.toLowerCase()}`}</Button>}
    </PageHeader>
    {guiding && guided && <GuidedCreateModal client={client} guided={guided} onNavigate={onNavigate} onClose={() => setGuiding(false)} onFullForm={() => { setGuiding(false); setCreating({}); }} />}
    {creating && <RecordModal client={client} object={object} presets={creating.presets} onNavigate={onNavigate} onClose={() => setCreating(false)} onSaved={(saved, next) => {
      if (next === 'close') onNavigate(recordRoute(object.apiName, saved.id));
      else setAttempt(value => value + 1);
    }} />}
    <div className="sr-only" aria-live="polite">{notice}</div>
    {notice && <Alert variant="info" title={notice} />}
    {compact && <div className="object-toolbar object-toolbar--compact">
      <Button type="button" variant="secondary" size="small" aria-expanded={showFilters} aria-controls={`object-filters-${object.keyPrefix}`} onClick={() => setFiltersOpen(value => !value)}>{t(showFilters ? 'objects.list.filters_hide' : filtering ? 'objects.list.filters_in_use' : 'objects.list.filters')}</Button>
      {viewSwitch}
    </div>}
    <form id={`object-filters-${object.keyPrefix}`} hidden={!showFilters} className="object-toolbar" role="search" onSubmit={event => { event.preventDefault(); setCursor(undefined); setSubmitted(search.trim()); }}>
      <TextField label={t.accessibleName('objects.list.search_label', {objects: object.pluralLabel.toLowerCase()})} hideLabel placeholder={searchLabel} value={search} maxLength={100} onChange={event => setSearch(event.target.value)} />
      <Button type="submit" variant="secondary">{t('objects.list.search')}</Button>
      {!bin && <Select label="Show" value={shown} onChange={event => { setCursor(undefined); setShown(event.target.value as typeof shown); }}>
        <option value="active">Active records</option>
        <option value="archived">Archived records</option>
        <option value="all">All records</option>
      </Select>}
      {object.access.delete && <Button type="button" variant="quiet" aria-pressed={bin} onClick={() => { setCursor(undefined); setBin(value => !value); if (bin && requestedBin) onNavigate(objectRoute(apiName)); }}>{t(bin ? 'recycle_bin.back' : 'recycle_bin.open')}</Button>}
      {!compact && viewSwitch}
    </form>
    {showBoard && boardField && <RecordBoard key={`${submitted}|${shown}|${attempt}`} client={client} object={object} field={boardField} search={submitted} status={shown} onOpen={record => onNavigate(recordRoute(object.apiName, record.id))}
      renderMoveForm={request => <BoardMoveForm client={client} object={object} field={boardField} request={request} onNavigate={onNavigate} />} />}
    {showCalendar && <RecordCalendar key={`${submitted}|${shown}|${attempt}`} client={client} object={object} fields={calendarFields} search={submitted} status={shown} onOpen={id => onNavigate(recordRoute(object.apiName, id))} onNew={presets => setCreating({presets})} preferenceScope={preferenceScope} />}
    {showTable && <>
    {page.status !== 'ready' && <LoadState load={page} what="list" onRetry={() => setAttempt(value => value + 1)} />}
    {bin && <RecycleBinNotice />}
    {page.status === 'ready' && page.value.records.length === 0 && <EmptyState title={bin ? t('recycle_bin.empty_title') : submitted ? 'No matching records' : shown === 'archived' ? `No archived ${object.pluralLabel.toLowerCase()}` : `No ${object.pluralLabel.toLowerCase()} yet`} description={bin ? t('recycle_bin.empty') : submitted ? 'Try a different search.' : shown === 'archived' ? 'Archived records appear here. They stay readable but leave lists and search.' : object.access.create ? `Create the first ${object.label.toLowerCase()} to get started.` : 'Records you can see will appear here.'} />}
    {/* On a phone, rows that swipe to their actions (and offer them in a ••• menu) stand in for the table. */}
    {page.status === 'ready' && page.value.records.length > 0 && compact && !bin && <RecordRows client={client} object={object} records={page.value.records} routeOf={record => recordRoute(object.apiName, record.id)} onNavigate={onNavigate}
      onChanged={saved => { setNotice(saved); setAttempt(value => value + 1); }} onCloseWithForm={(record, field, value) => setClosingRow({record, field, value})} />}
    {page.status === 'ready' && page.value.records.length > 0 && compact && bin && <DeletedRows object={object} records={page.value.records} deletedOn={deletedOn} failure={restoreFailure} busy={restoring !== null} onRestore={record => void restore(record)} />}
    {closingRow && <RecordModal client={client} object={object} record={closingRow.record} title={t('objects.rows.close_as', {value: closingRow.field.options.find(option => option.value === closingRow.value)?.label ?? closingRow.value})} changes={{[closingRow.field.apiName]: closingRow.value}} offerNew={false} onNavigate={onNavigate} onClose={() => setClosingRow(null)} onSaved={saved => { setClosingRow(null); setNotice(t('objects.rows.saved', {name: saved.name})); setAttempt(value => value + 1); }} />}
    {page.status === 'ready' && page.value.records.length > 0 && !compact && <div className="object-table-wrap">
      <table className="object-table">
        <caption className="sr-only">{object.pluralLabel}</caption>
        <thead><tr><th scope="col">{object.nameLabel}</th>{columns.map(field => <th scope="col" key={field.apiName}>{field.label}</th>)}<th scope="col">{bin ? t('recycle_bin.deleted') : 'Last modified'}</th>{bin && <th scope="col"><span className="sr-only">{t('common.actions')}</span></th>}</tr></thead>
        <tbody>{page.value.records.map(record => <Fragment key={record.id}><tr>
          <th scope="row">{bin ? record.name : <a href={recordRoute(object.apiName, record.id)} onClick={event => { event.preventDefault(); onNavigate(recordRoute(object.apiName, record.id)); }}>{record.name}</a>}{record.archivedAt && <> <Badge variant="warning">{t('objects.archived')}</Badge></>}</th>
          {columns.map(field => <td key={field.apiName}>{formatValue(field, record.values[field.apiName], record.related)}</td>)}
          <td>{bin ? deletedOn(record) : formatRecordTimestamp(record.updatedAt)}</td>
          {bin && <td><RestoreButton record={record} busy={restoring !== null} onRestore={record => void restore(record)} /></td>}
        </tr>
        {bin && restoreFailure?.id === record.id && <tr><td colSpan={columns.length + 3}><Alert variant="danger" title={restoreFailure.text} /></td></tr>}
        </Fragment>)}</tbody>
      </table>
    </div>}
    {page.status === 'ready' && (cursor || page.value.nextCursor) && <div className="object-pager">
      {cursor && <Button variant="secondary" onClick={() => setCursor(undefined)}>{t('objects.list.first_page')}</Button>}
      {page.value.nextCursor && <Button variant="secondary" onClick={() => setCursor(page.value.nextCursor ?? undefined)}>{t('objects.list.next_page')}</Button>}
    </div>}
    </>}
  </div>;
}

/** The record form for a board move that needs it (ADR 0037 §2): the new value set, so rules that need more fields are met in one save. */
function BoardMoveForm({client, object, field, request, onNavigate}: {client: ObjectsClient; object: ObjectDescription; field: ObjectField; request: BoardFormRequest; onNavigate: Navigate}) {
  const t = useT();
  const closing = optionOutcome(request.option) !== 'open';
  return <RecordModal client={client} object={object} record={request.record} title={t(closing ? 'board.form.close_title' : 'board.form.move_title', {stage: request.option.label})} changes={{[field.apiName]: request.option.value}} offerNew={false} onNavigate={onNavigate} onClose={request.onClose} onSaved={saved => request.onSaved(saved)} />;
}

export type ObjectView = 'table' | 'board' | 'calendar';

/** The view a member last chose for an object on this device; a convenience, so any storage failure means the table. */
function storedView(key: string): ObjectView {
  try {
    const stored = window.localStorage.getItem(key);
    return stored === 'board' || stored === 'calendar' ? stored : 'table';
  } catch {
    return 'table';
  }
}

function rememberView(key: string, view: ObjectView) {
  try {
    window.localStorage.setItem(key, view);
  } catch {
    // Not remembered: the choice still holds until the page changes.
  }
}

function UserLink({user, onNavigate}: {user: ObjectRecord['owner']; onNavigate: Navigate}) {
  if (!user) return <>Not recorded</>;
  const route = `/users/${encodeURIComponent(user.id)}`;
  return <a href={route} onClick={event => { event.preventDefault(); onNavigate(route); }}>{user.name ?? 'Workspace member'}</a>;
}

function FieldValue({field, value, related, relatedObjects = {}, onNavigate}: {field: ObjectField; value: unknown; related: Record<string, string>; relatedObjects?: Record<string, string>; onNavigate: Navigate}) {
  if (field.type === 'address') return <AddressDisplay value={value} empty={<span className="object-value--empty">Not set</span>} />;
  const text = formatValue(field, value, related);
  if (!text) return <span className="object-value--empty">Not set</span>;
  // A related-to value names its object only when the caller can read the target.
  const target = typeof value === 'string' ? (field.type === 'related_to' ? relatedObjects[value] : isReference(field.type) ? field.referenceObject : null) : null;
  if (target && typeof value === 'string') {
    const route = recordRoute(target, value);
    return <a href={route} onClick={event => { event.preventDefault(); onNavigate(route); }}>{text}</a>;
  }
  if (field.type === 'email') return <a href={`mailto:${text}`}>{text}</a>;
  if (field.type === 'phone') { const href = telHref(value); if (href) return <a href={href}>{text}</a>; }
  if (field.type === 'url' && /^https?:\/\//i.test(text)) return <a href={text} rel="noreferrer noopener" target="_blank">{text}</a>;
  return <>{text}</>;
}

/** One record of an engine object, with inline edit and delete. */
export function ObjectRecordPage({client, apiName, recordId, onNavigate, headingRef, draftId, memberName = ''}: {client: ObjectsClient; apiName: string; recordId: string; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>; draftId?: string; memberName?: string}) {
  const [objectLoad, retryObject] = useObject(client, apiName);
  const [load, setLoad] = useState<Load<ObjectRecord>>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [editing, setEditing] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [error, setError] = useState('');
  const [archiving, setArchiving] = useState(false);
  const [notice, setNotice] = useState('');
  const [running, setRunning] = useState<QuickAction | null>(null);
  const [pressing, setPressing] = useState<string | null>(null);
  const runningNow = useRef(false);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [relatedRefresh, setRelatedRefresh] = useState(0);
  // What became of the message the last action prepared (ADR 0041 §9), as on My day.
  const messages = usePreparedMessage(client.prepareActionMessage?.bind(client));
  // The path (ADR 0037 §2): a move in flight, and a closing value whose form is open.
  const [moving, setMoving] = useState(false);
  const [closing, setClosing] = useState<PicklistOption | null>(null);
  const object = objectLoad.status === 'ready' ? objectLoad.value : undefined;
  const actions = useQuickActions(client, apiName);
  const t = useT();
  // A draft of this record (ADR 0036 §8): a quiet notice, or opened straight from Drafts.
  const [draftsSeen, setDraftsSeen] = useState(0);
  const drafts = useDraftList(draftsSeen);
  const [resume, setResume] = useState<StoredDraft | undefined>();
  const opening = useRef(draftId);
  // On a device a sync can hand a change back while this page is open (ADR
  // 0024 §3): the drafts are read again when the page becomes visible and
  // every minute while it is, as the conflict notice does, so the warning
  // appears without the member reopening the record.
  const draftsRuntime = useDrafts();
  const draftsOnDevice = draftsRuntime?.status === 'ready' && draftsRuntime.contribution.store === 'host';
  useEffect(() => {
    if (!draftsOnDevice) return;
    const look = () => { if (document.visibilityState === 'visible') setDraftsSeen(value => value + 1); };
    document.addEventListener('visibilitychange', look);
    const timer = window.setInterval(look, DRAFTS_LOOK_AGAIN_MS);
    return () => { document.removeEventListener('visibilitychange', look); window.clearInterval(timer); };
  }, [draftsOnDevice]);

  useEffect(() => {
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.getRecord(apiName, recordId, controller.signal)
      .then(value => { if (!controller.signal.aborted) setLoad({status: 'ready', value}); })
      .catch(reason => { if (!controller.signal.aborted) setLoad(failed(reason)); });
    return () => controller.abort();
  }, [client, apiName, recordId, attempt]);

  // Reads the record again in place, keeping the page, after a save was
  // refused because the record is no longer as the page showed it.
  const refreshRecord = async () => {
    try {
      const value = await client.getRecord(apiName, recordId);
      setLoad({status: 'ready', value});
    } catch {
      // The page keeps what it shows; the error already says what happened.
    }
  };

  const record = load.status === 'ready' ? load.value : undefined;
  // A change handed back while the page was open put the office's value in
  // the record: it is read again in place, unless a form is open over it.
  const returnedDraft = record ? returnedDraftFor(drafts.drafts, apiName, record.id) : undefined;
  const returnedMark = returnedDraft ? `${returnedDraft.meta.id}:${returnedDraft.meta.revision}` : '';
  const returnedSeen = useRef<string | null>(null);
  useEffect(() => {
    if (!drafts.loaded || !record) return;
    const before = returnedSeen.current;
    if (before === returnedMark) return;
    // A hand-back that arrives under an open form stays unseen until the
    // form closes, so the record is read then.
    if (before !== null && returnedMark && (editing || running)) return;
    returnedSeen.current = returnedMark;
    if (before === null || !returnedMark) return;
    void refreshRecord();
    // A hand-back arriving, or the form over one closing, reads the record again.
  }, [drafts.loaded, returnedMark, editing, running]);
  // Call (the record's own phone, or the first related record's): a link only, so it grants nothing.
  const call = useCallTarget(client, object, record && !record.isDeleted ? record : undefined);
  useEffect(() => { if (record) document.title = `${record.name} - Limiara`; }, [record]);
  // Open from Drafts: an edit draft opens Edit, an action draft its action, or Edit when the action is gone (ADR 0036 §5).
  useEffect(() => {
    const wanted = opening.current;
    if (!wanted || !record || !drafts.loaded) return;
    const found = drafts.drafts.find(item => item.meta.id === wanted);
    opening.current = undefined;
    if (!found) return;
    const key = found.document.key;
    const action = key.kind === 'action' ? actions.list.find(item => item.name === key.action && item.kind === 'update') : undefined;
    setResume(found);
    if (action) setRunning(action);
    else setEditing(true);
  }, [record, drafts, actions.list]);

  if (!object || !record) {
    const pending = !object ? objectLoad : load;
    return <div className="content-canvas object-page"><PageHeader breadcrumb={object ? `Objects / ${object.label}` : 'Objects'} title={object?.label ?? 'Record'} headingRef={headingRef} /><LoadState load={pending} what={!object ? 'object' : 'record'} onRetry={!object ? retryObject : () => setAttempt(value => value + 1)} /></div>;
  }

  const remove = async () => {
    try {
      await client.deleteRecord(object.apiName, record.id, record.version);
      onNavigate(objectRoute(object.apiName));
    } catch (reason) {
      setConfirmDelete(false);
      setError(reason instanceof ObjectsApiError && reason.code === 'records.delete_restricted'
        ? 'This record cannot be deleted while other records point to it.'
        : reason instanceof Error ? reason.message : 'The record could not be deleted.');
    }
  };

  // Archiving is an edit (ADR 0035 G1): it moves the version, so the page takes the saved record.
  const toggleArchive = async () => {
    const archive = record.archivedAt === null;
    setError('');
    setNotice('');
    setArchiving(true);
    try {
      const saved = archive
        ? await client.archiveRecord(object.apiName, record.id, record.version)
        : await client.unarchiveRecord(object.apiName, record.id, record.version);
      setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      setNotice(archive ? `${record.name} was archived.` : `${record.name} was restored from the archive.`);
    } catch (reason) {
      setError(archiveProblem(reason, archive));
    } finally {
      setArchiving(false);
    }
  };

  // A path move is an ordinary edit with the record's version: a conflict keeps the record as it was.
  const pathField = pathFieldOf(object);
  const move = async (value: string) => {
    if (!pathField) return;
    setError('');
    setNotice('');
    setMoving(true);
    try {
      const saved = await client.updateRecord(object.apiName, record.id, record.version, {[pathField.apiName]: value});
      setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      const label = pathField.options.find(option => option.value === value)?.label ?? value;
      setNotice(`${pathField.label} is now ${label}.`);
    } catch (reason) {
      setError(pathProblem(reason, pathField.label));
      // A rule or someone else's change kept the step: show the record as it is now.
      if (reason instanceof ObjectsApiError && (reason.reason === 'conflict' || reason.reason === 'invalid')) await refreshRecord();
    } finally {
      setMoving(false);
    }
  };

  // Record-level rights (ADR 0016) refine the object's permissions.
  const canEdit = record.rights ? record.rights.edit : object.access.edit;
  const canDelete = record.rights ? record.rights.delete : object.access.delete;
  // An action grants nothing (ADR 0032 §3): it shows only where the member could do the same through the full form.
  // Nor where a value it sets without asking is one the member may not change (G5).
  // An action offered only from some statuses shows only while the record holds one (ADR 0041 §7).
  const available = actions.list.filter(action => {
    const form = action.kind === 'update' ? object : actionTarget(action, actions.targets);
    const allowed = action.kind === 'update' ? canEdit : form?.access.create === true;
    return allowed && form !== undefined && canCompleteAction(action, form) && offeredOn(action, record);
  });
  // A saved action that prepares a message then has it written and opened,
  // in the iPhone app only; everywhere else the action only saves.
  const prepareMessage = async (action: QuickAction) => {
    if (!action.message) return;
    const told = await messages.run(object.apiName, record.id, action.name);
    if (told) setNotice(told);
  };
  // An action that asks for nothing runs on one press, through its own route;
  // one that confirms asks for a second press first.
  const runNow = async (action: QuickAction) => {
    // A ref, not state: two presses before the page draws again run once.
    if (runningNow.current) return;
    setError('');
    if (action.confirm && confirming !== action.name) {
      setConfirming(action.name);
      return;
    }
    setConfirming(null);
    runningNow.current = true;
    setPressing(action.name);
    messages.clear();
    try {
      const saved = await client.runQuickAction(object.apiName, record.id, action.name, record.version, {});
      setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      setNotice(t('objects.action.ran', {action: action.label, record: saved.name}));
      await prepareMessage(action);
    } catch (reason) {
      const stale = reason instanceof ObjectsApiError && reason.reason === 'conflict';
      setError(reason instanceof ObjectsApiError && reason.code === 'quick_actions.not_offered' ? t('objects.action.not_offered')
        : stale ? t('objects.action.changed')
        : reason instanceof ObjectsApiError && reason.issues.length ? reason.issues.map(issue => issueMessage(issue, t)).join(' ')
        : t('objects.action.failed'));
      // Show the record as it is now: what changed it, or why the action went.
      if (stale) await refreshRecord();
    } finally {
      runningNow.current = false;
      setPressing(null);
    }
  };
  const runningTarget = running?.kind === 'create' ? actionTarget(running, actions.targets) : undefined;
  const editDraft = editDraftFor(drafts.drafts, object.apiName, record.id);
  const closeForm = () => { setResume(undefined); setDraftsSeen(value => value + 1); };

  return <div className="content-canvas object-page">
    <PageHeader breadcrumb={`Objects / ${object.label}`} title={record.name} headingRef={headingRef} badge={record.archivedAt && <Badge variant="warning">Archived</Badge>}>
      {call && <a className="ui-button ui-button--secondary ui-button--medium" href={call.href}><span><Phone aria-hidden="true" weight="bold" />{call.own ? t('objects.record.call') : t('objects.record.call_name', {name: call.name})}</span></a>}
      <AddToContactsButton object={object} record={record} onNotice={setNotice} onError={setError} />
      {available.map(action => action.kind === 'update' && action.fields.length === 0
        ? <React.Fragment key={action.name}>
          <Button variant="secondary" aria-disabled={pressing !== null || undefined} aria-busy={pressing === action.name || undefined} aria-label={confirming === action.name ? t('objects.action.confirm_action', {action: action.label}) : undefined} onClick={() => void runNow(action)}>{confirming === action.name ? t('objects.action.confirm') : action.label}</Button>
          {confirming === action.name && <Button variant="quiet" aria-disabled={pressing !== null || undefined} onClick={() => { if (pressing === null) setConfirming(null); }}>{t('common.cancel')}</Button>}
        </React.Fragment>
        : <Button key={action.name} variant="secondary" aria-haspopup="dialog" onClick={() => { setError(''); setRunning(action); }}>{action.label}</Button>)}
      {canEdit && <Button variant="secondary" aria-haspopup="dialog" onClick={() => { setError(''); setEditing(true); }}>Edit</Button>}
      {canEdit && <Button variant="secondary" disabled={archiving} aria-busy={archiving || undefined} onClick={() => void toggleArchive()}>{record.archivedAt ? 'Unarchive' : 'Archive'}</Button>}
      {canDelete && <Button variant="danger" onClick={() => setConfirmDelete(true)}>Delete</Button>}
    </PageHeader>
    <div className="sr-only" aria-live="polite">{notice}</div>
    {error && <Alert variant="danger" title={error} />}
    <PreparedMessageNotice messages={messages} record={record.id} />
    <ArchivedNotice record={record} />
    <RecordConflictNotice apiName={object.apiName} recordId={record.id} onNavigate={onNavigate} />
    <ReturnedEditsNotice draft={returnedDraft} onNavigate={onNavigate} />
    {editDraft && !editing && canEdit && <p className="draft-notice">Unsaved draft from {formatDraftTime(editDraft.meta.changedAt)} <Button type="button" size="small" variant="secondary" aria-haspopup="dialog" onClick={() => { setError(''); setEditing(true); }}>Continue editing</Button></p>}
    {confirmDelete && <div className="object-confirm" role="alertdialog" aria-labelledby="object-confirm-title" aria-describedby="object-confirm-help">
      <p><strong id="object-confirm-title">{t.rich('objects.rows.delete_confirm', {name: quote(record.name)})}</strong> <span id="object-confirm-help">{t('objects.rows.delete_help', {days: RECYCLE_BIN_RETENTION_DAYS})}</span></p>
      <div className="object-page__actions"><Button variant="danger" onClick={() => void remove()} autoFocus>{t('common.delete')}</Button><Button variant="secondary" onClick={() => setConfirmDelete(false)}>{t('common.cancel')}</Button></div>
    </div>}
    {editing && <RecordModal client={client} object={object} record={record} resume={resume} onNavigate={onNavigate} onClose={() => { setEditing(false); closeForm(); }} onSaved={(saved, next) => {
      // The first save is this record's edit; after Save & New, saves create others.
      if (saved.id === record.id) setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      else if (next === 'close') onNavigate(recordRoute(object.apiName, saved.id));
      if (next === 'close') { setEditing(false); closeForm(); }
    }} />}
    {running?.kind === 'update' && <RecordModal client={client} object={object} record={record} title={running.label} only={running.fields} always={running.presets} offerNew={false} run={runsAsAction(running) ? running.name : undefined} draftContext={{action: {name: running.name, label: running.label}}} resume={resume} onNavigate={onNavigate} onClose={() => { setRunning(null); closeForm(); }} onSaved={saved => {
      setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      const ran = runsAsAction(running) ? running : null;
      setRunning(null);
      closeForm();
      messages.clear();
      if (ran) void prepareMessage(ran);
    }} />}
    {closing && pathField && <RecordModal client={client} object={object} record={record} title={`Close as ${closing.label}`} changes={{[pathField.apiName]: closing.value}} offerNew={false} onNavigate={onNavigate} onClose={() => setClosing(null)} onSaved={saved => {
      setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}});
      // The member may pick another value in the form: say what was saved.
      const value = saved.values[pathField.apiName];
      const option = pathField.options.find(item => item.value === value);
      setNotice(option ? (optionOutcome(option) === 'open' ? `${pathField.label} is now ${option.label}.` : `${saved.name} was closed as ${option.label}.`) : `${saved.name} was saved.`);
      setClosing(null);
    }} />}
    {running?.kind === 'create' && runningTarget && running.targetField && <RecordModal client={client} object={runningTarget} title={running.label} presets={{[running.targetField]: {value: record.id, label: record.name}}} only={running.fields} always={running.presets} draftContext={{parent: {object: object.apiName, id: record.id, field: running.targetField, name: record.name}, action: {name: running.name, label: running.label}}} onNavigate={onNavigate}
      // As with New on a related list, the member stays on this record and its lists show what they added.
      onClose={() => setRunning(null)} onSaved={(_, next) => { setRelatedRefresh(value => value + 1); if (next === 'close') setRunning(null); }} />}
    <RecordProgress object={object.apiName} record={record} />
    {pathField && <RecordPath object={object} field={pathField} record={record} canEdit={canEdit} busy={moving} onMove={value => void move(value)} onClose={option => { setError(''); setClosing(option); }} />}
    <section aria-label="Details" className="object-section">
      <h2>Details</h2>
      <dl className="object-fields">
        <div><dt>{object.nameLabel}</dt><dd>{record.name}</dd></div>
        {readableFields(object.fields).filter(field => isShown(object, field, apiName => record.values[apiName])).map(field => <div key={field.apiName}><dt>{field.label}</dt><dd><FieldValue field={field} value={record.values[field.apiName]} related={record.related} relatedObjects={record.relatedObjects} onNavigate={onNavigate} /></dd></div>)}
      </dl>
    </section>
    <RecordNotes client={client} object={object} record={record} canEdit={canEdit} memberName={memberName} onSaved={(saved, message) => { setLoad({status: 'ready', value: {...saved, rights: saved.rights ?? record.rights}}); setNotice(message); }} />
    <RelatedLists client={client} apiName={object.apiName} recordId={record.id} recordName={record.name} refresh={relatedRefresh} onNavigate={onNavigate} />
    {/* Its actions reuse the quick-action modal above; a save refreshes it with the related lists. */}
    <ActivityTimeline client={client} apiName={object.apiName} recordId={record.id} recordName={record.name} actions={available} refresh={relatedRefresh} onRun={action => { setError(''); setRunning(action); }} onNavigate={onNavigate} />
    <section aria-label="System information" className="object-section">
      <h2>System information</h2>
      <dl className="object-fields">
        <div><dt>Owner</dt><dd><UserLink user={record.owner} onNavigate={onNavigate} /></dd></div>
        <div><dt>Created by</dt><dd><UserLink user={record.createdBy} onNavigate={onNavigate} />, {formatRecordTimestamp(record.createdAt)}</dd></div>
        <div><dt>Last modified by</dt><dd><UserLink user={record.updatedBy} onNavigate={onNavigate} />, {formatRecordTimestamp(record.updatedAt)}</dd></div>
        <div><dt>Record ID</dt><dd><code>{record.id}</code></dd></div>
      </dl>
    </section>
    {/* After a transfer the caller may no longer see the record; reload to find out. */}
    <SharingPanel client={client} object={object} record={record} onTransferred={() => setAttempt(value => value + 1)} />
    <HistoryPanel client={client} object={object} record={record} onNavigate={onNavigate} />
  </div>;
}

/** What the member reads when archiving or unarchiving fails. */
export function archiveProblem(reason: unknown, archive: boolean): string {
  const code = reason instanceof ObjectsApiError ? reason.code : '';
  if (code === 'records.already_archived' || code === 'records.not_archived' || code === 'records.version_conflict') return 'This record changed since it was opened. Reload it and try again.';
  if (code === 'records.deleted') return 'This record is in the recycle bin. Restore it first.';
  if (reason instanceof ObjectsApiError && reason.reason === 'denied') return 'You do not have permission to change this record.';
  return archive ? 'The record could not be archived. Try again in a moment.' : 'The record could not be restored from the archive. Try again in a moment.';
}

/** The archived state of a record (ADR 0035 G1): readable by id, left out of lists. */
export function ArchivedNotice({record}: {record: ObjectRecord}) {
  if (!record.archivedAt) return null;
  return <Alert variant="info" title="This record is archived">Archived {formatRecordTimestamp(record.archivedAt)}. It stays readable here but is left out of lists, search, lookup pickers and related lists.</Alert>;
}

/** The child object a create action makes records of, when the member's description of it names the action's reference field. */
function actionTarget(action: QuickAction, targets: Record<string, ObjectDescription>): ObjectDescription | undefined {
  const target = action.targetObject ? targets[action.targetObject] : undefined;
  return target?.fields.some(field => field.apiName === action.targetField) ? target : undefined;
}

/**
 * An object's quick actions in position order (ADR 0032), with the child
 * objects of its create actions described to learn whether the member may
 * create them. A failure leaves the page without actions.
 */
function useQuickActions(client: ObjectsClient, apiName: string): {list: QuickAction[]; targets: Record<string, ObjectDescription>} {
  const [list, setList] = useState<QuickAction[]>([]);
  const [targets, setTargets] = useState<Record<string, ObjectDescription>>({});
  useEffect(() => {
    const controller = new AbortController();
    setList([]);
    setTargets({});
    client.quickActions(apiName, controller.signal)
      .then(actions => {
        if (controller.signal.aborted) return;
        setList([...actions].sort((left, right) => left.position - right.position || left.name.localeCompare(right.name)));
        for (const target of new Set(actions.flatMap(action => action.kind === 'create' && action.targetObject ? [action.targetObject] : []))) {
          client.describe(target, controller.signal)
            .then(description => { if (!controller.signal.aborted) setTargets(known => ({...known, [target]: description})); })
            // Without a description the action is not offered.
            .catch(() => undefined);
        }
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [client, apiName]);
  return {list, targets};
}

/** The records of other objects that point at this one (ADR 0028), each list showing only what the member may see. */
export function RelatedLists({client, apiName, recordId, recordName, refresh = 0, onNavigate}: {client: ObjectsClient; apiName: string; recordId: string; recordName?: string; refresh?: number; onNavigate: Navigate}) {
  const [load, setLoad] = useState<Load<RelatedList[]>>({status: 'loading'});
  const [more, setMore] = useState<Record<string, 'loading' | 'error'>>({});
  const [ownAttempt, setAttempt] = useState(0);
  // A save elsewhere on the page, such as a quick action, refreshes the lists too.
  const attempt = ownAttempt + refresh;
  // The child objects, described to learn whether the member may create them (ADR 0032 §1).
  const [children, setChildren] = useState<Record<string, ObjectDescription>>({});
  const [creating, setCreating] = useState<RelatedList | null>(null);
  const [refreshFailed, setRefreshFailed] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    if (attempt === 0) setLoad({status: 'loading'});
    client.relatedLists(apiName, recordId, controller.signal)
      .then(value => {
        if (controller.signal.aborted) return;
        setLoad({status: 'ready', value});
        setRefreshFailed(false);
        for (const object of new Set(value.map(list => list.object))) {
          client.describe(object, controller.signal)
            .then(description => { if (!controller.signal.aborted) setChildren(known => ({...known, [object]: description})); })
            // Without a description the list simply offers no New.
            .catch(() => undefined);
        }
      })
      .catch(reason => {
        if (controller.signal.aborted) return;
        // A refresh after a save keeps what is shown, and any open form with it.
        if (attempt > 0) setRefreshFailed(true);
        else setLoad(failed(reason));
      });
    return () => controller.abort();
  }, [client, apiName, recordId, attempt]);
  if (load.status === 'loading') return <section aria-label="Related" className="object-section"><h2>Related</h2><Skeleton lines={3} /></section>;
  if (load.status !== 'ready') return <section aria-label="Related" className="object-section"><h2>Related</h2><p className="object-form__meta">Related records could not be loaded.</p></section>;
  if (load.value.length === 0) return null;
  const key = (list: RelatedList) => `${list.object}/${list.field}`;
  // Two lists from one object are told apart by the field they use.
  const repeated = new Set(load.value.map(list => list.object).filter((object, index, all) => all.indexOf(object) !== index));
  const showMore = async (list: RelatedList) => {
    if (!list.nextCursor) return;
    setMore(state => ({...state, [key(list)]: 'loading'}));
    try {
      const next = await client.relatedRecords(apiName, recordId, list.object, list.field, list.nextCursor);
      setLoad(state => state.status === 'ready' ? {status: 'ready', value: state.value.map(item => key(item) === key(list) ? {...item, records: [...item.records, ...next.records], nextCursor: next.nextCursor} : item)} : state);
      setMore(state => { const {[key(list)]: _, ...rest} = state; return rest; });
    } catch {
      setMore(state => ({...state, [key(list)]: 'error'}));
    }
  };
  return <section aria-label="Related" className="object-section">
    <h2>Related</h2>
    {load.value.map(list => {
      const headingId = `related-${list.object}-${list.field}`.replace(/[^a-zA-Z0-9_-]/g, '-');
      return <section key={key(list)} className="object-related" aria-labelledby={headingId}>
        <div className="object-related__header">
          <h3 id={headingId}>{list.objectPluralLabel}{repeated.has(list.object) ? ` (${list.fieldLabel})` : ''}</h3>
          {children[list.object]?.access.create && canSetField(children[list.object] as ObjectDescription, list.field) && <Button size="small" variant="secondary" aria-haspopup="dialog" aria-label={`New ${children[list.object]?.label.toLowerCase()}${repeated.has(list.object) ? ` (${list.fieldLabel})` : ''}`} onClick={() => setCreating(list)}>New</Button>}
        </div>
        {list.records.length === 0
          ? <p className="object-form__meta">No {list.objectPluralLabel.toLowerCase()} you can see.</p>
          : <ul className="object-related__list">{list.records.map(item => <li key={item.id}><a href={recordRoute(list.object, item.id)} onClick={event => { event.preventDefault(); onNavigate(recordRoute(list.object, item.id)); }}>{item.name}</a></li>)}</ul>}
        {list.nextCursor && <Button variant="secondary" loading={more[key(list)] === 'loading'} onClick={() => void showMore(list)}>Show more</Button>}
        {more[key(list)] === 'error' && <Alert variant="danger" title={`More ${list.objectPluralLabel.toLowerCase()} could not be loaded. Try again.`} />}
      </section>;
    })}
    {refreshFailed && <Alert variant="warning" title="The related lists could not be refreshed. Reload the page to see the latest records." />}
    {creating && children[creating.object] && <RecordModal client={client} object={children[creating.object] as ObjectDescription} presets={{[creating.field]: {value: recordId, label: recordName ?? recordId}}} draftContext={{parent: {object: apiName, id: recordId, field: creating.field, name: recordName ?? recordId}}} onNavigate={onNavigate}
      // The member stays on this record; the list shows what they added.
      onClose={() => setCreating(null)} onSaved={(_, next) => { setAttempt(value => value + 1); if (next === 'close') setCreating(null); }} />}
  </section>;
}

/** Tracks Save & New: each new record gets a fresh form, and the last one saved is announced. */
function useSaveAndNew() {
  const [form, setForm] = useState(0);
  const [created, setCreated] = useState<ObjectRecord | null>(null);
  return {form, created, next: (saved: ObjectRecord) => { setCreated(saved); setForm(value => value + 1); }, reset: () => setCreated(null)};
}

function Created({object, record, onNavigate}: {object: ObjectDescription; record: ObjectRecord; onNavigate: Navigate}) {
  return <Alert variant="success" title={`${record.name} was saved.`}>
    Enter the next {object.label.toLowerCase()}, or <a href={recordRoute(object.apiName, record.id)} onClick={event => { event.preventDefault(); onNavigate(recordRoute(object.apiName, record.id)); }}>open {record.name}</a>.
  </Alert>;
}

/** Where a form's draft belongs (ADR 0036 §2): the parent a new record starts under, and the quick action it runs. */
export type DraftContext = {parent?: DraftParent & {name: string}; action?: {name: string; label: string}};

/** The draft key of one form: edits per record (and action), each new-record form its own draft. */
export function formDraftKey(object: ObjectDescription, record: ObjectRecord | undefined, context: DraftContext, newDraft: string): DraftKey {
  if (record) return context.action ? {kind: 'action', object: object.apiName, record: record.id, action: context.action.name} : {kind: 'edit', object: object.apiName, record: record.id};
  const parent = context.parent ? {object: context.parent.object, id: context.parent.id, field: context.parent.field} : undefined;
  return {kind: 'create', object: object.apiName, draft: newDraft, parent, action: context.action?.name};
}

/** New on an object with unsaved new-record drafts first asks which to continue (ADR 0036 §8). */
function useCreateChooser(object: ObjectDescription, creating: boolean, context: DraftContext, resume?: StoredDraft) {
  const runtime = useDrafts();
  const list = useDraftList();
  const [choice, setChoice] = useState<'pending' | 'new' | StoredDraft>(resume ?? 'pending');
  const parent = context.parent ? {object: context.parent.object, id: context.parent.id, field: context.parent.field} : undefined;
  const drafts = creating && runtime?.status === 'ready' ? createDraftsFor(list.drafts, object.apiName, parent, context.action?.name) : [];
  // Offered above a fresh form, so the form is never replaced while the list loads or while the member types.
  const offering = choice === 'pending' && creating && runtime?.status === 'ready' && list.loaded && drafts.length > 0;
  return {
    offering,
    drafts,
    resume: typeof choice === 'object' ? choice : undefined,
    expiryDays: runtime?.contribution.expiryDays ?? 7,
    choose: (next: 'new' | StoredDraft) => setChoice(next),
  };
}

/**
 * Create or edit in a modal over the current page. Save opens the record
 * (or, when editing, shows it updated); Save & New keeps the modal open on
 * a blank form for the next record.
 */
export function RecordModal({client, object, record, presets, title, only, always, changes, offerNew, run, onClose, onSaved, onNavigate, draftContext = {}, resume}: {client: ObjectsClient; object: ObjectDescription; record?: ObjectRecord; presets?: Presets; title?: string; only?: readonly string[]; always?: Record<string, unknown>; changes?: Record<string, unknown>; offerNew?: boolean; run?: string; onClose: () => void; onSaved: (record: ObjectRecord, next: AfterSave) => void; onNavigate: Navigate; draftContext?: DraftContext; resume?: StoredDraft}) {
  const sequence = useSaveAndNew();
  // After Save & New on an edit, the modal goes on to create a record.
  const [editing, setEditing] = useState(record);
  // A save in flight keeps the modal open, so its result is never lost.
  const [saving, setSaving] = useState(false);
  // Cancel and Escape go through the form, which may ask about its draft.
  const cancel = useRef<(() => void) | null>(null);
  const chooser = useCreateChooser(object, !editing && sequence.form === 0, draftContext, resume);
  const newDraft = useMemo(() => crypto.randomUUID(), [sequence.form]);
  const noun = object.label.toLowerCase();
  // An edit that became a create after Save & New starts its drafts afresh, without the action.
  const context = editing || sequence.form === 0 ? draftContext : {parent: draftContext.parent};
  return <Modal title={title ?? (editing ? `Edit ${editing.name}` : `New ${noun}`)} onClose={() => (cancel.current ?? onClose)()} busy={saving}>
    {sequence.created && <Created object={object} record={sequence.created} onNavigate={onNavigate} />}
    {chooser.offering && <CreateDraftChooser drafts={chooser.drafts} expiryDays={chooser.expiryDays} onContinue={chooser.choose} onStartNew={() => chooser.choose('new')} />}
    {/* Each form after Save & New takes focus, since the one that had it is gone. */}
    {<RecordForm key={`${sequence.form}-${chooser.resume?.meta.id ?? ''}`} focusFirst={sequence.form > 0 || (chooser.resume !== undefined && !resume)} onSavingChange={setSaving} client={client} object={object} record={editing} presets={editing ? undefined : presets} only={only} always={always} changes={editing ? changes : undefined} offerNew={offerNew} run={editing ? run : undefined} cancelRef={cancel} draft={{key: formDraftKey(object, editing, context, chooser.resume ? (chooser.resume.document.key.kind === 'create' ? chooser.resume.document.key.draft : newDraft) : newDraft), resume: sequence.form === 0 ? chooser.resume : undefined, parentName: draftContext.parent?.name, action: context.action}} onCancel={onClose} onSaved={(saved, next) => {
        onSaved(saved, next);
        if (next === 'new') { setEditing(undefined); sequence.next(saved); }
      }} />}
  </Modal>;
}

/** Create page for an engine object, for links straight to a new record; `draftId` continues a draft from Drafts. */
export function NewRecordPage({client, apiName, onNavigate, headingRef, draftId}: {client: ObjectsClient; apiName: string; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>; draftId?: string}) {
  const [objectLoad, retryObject] = useObject(client, apiName);
  const sequence = useSaveAndNew();
  const object = objectLoad.status === 'ready' ? objectLoad.value : undefined;
  const opened = useOpenedDraft(client, draftId);
  // A guided create's draft continues in its wizard while the member is served it (ADR 0046 §1); otherwise the full form takes its fields.
  const guided = useGuidedCreate(apiName);
  const [fullForm, setFullForm] = useState(false);
  const openedKey = opened.status === 'ready' ? opened.draft.document.key : undefined;
  const guidedDraft = !fullForm && guided && openedKey?.kind === 'create' && openedKey.guided === guided.id && opened.status === 'ready' ? opened.draft : undefined;
  useEffect(() => { if (object) document.title = `New ${object.label.toLowerCase()} - Limiara`; }, [object]);
  if (!object || opened.status === 'loading') return <div className="content-canvas object-page"><PageHeader breadcrumb="Objects" title="New record" headingRef={headingRef} /><LoadState load={object ? {status: 'loading'} : objectLoad} what="object" onRetry={retryObject} /></div>;
  return <div className="content-canvas object-page">
    <PageHeader breadcrumb={`Objects / ${object.label}`} title={`New ${object.label.toLowerCase()}`} headingRef={headingRef} />
    {sequence.created && <Created object={object} record={sequence.created} onNavigate={onNavigate} />}
    {opened.status === 'gone' && <Alert variant="info" title="That draft is no longer here. It may have been saved, discarded or expired." />}
    {guidedDraft && guided && <GuidedCreateModal client={client} guided={guided} resume={guidedDraft} onNavigate={onNavigate} onClose={() => onNavigate(objectRoute(object.apiName))} onFullForm={() => setFullForm(true)} />}
    {object.access.create
      ? !guidedDraft && <NewRecordForm key={sequence.form} client={client} object={object} first={sequence.form === 0} resume={sequence.form === 0 && opened.status === 'ready' && !(openedKey?.kind === 'create' && openedKey.guided) ? opened.draft : undefined} presets={sequence.form === 0 && opened.status === 'ready' ? opened.presets : undefined} context={sequence.form === 0 && opened.status === 'ready' ? opened.context : {}} onCancel={() => onNavigate(objectRoute(object.apiName))} onSaved={(saved, next) => next === 'new' ? sequence.next(saved) : onNavigate(recordRoute(object.apiName, saved.id))} />
      : <Alert variant="warning" title="Permission needed">You do not have permission to create {object.pluralLabel.toLowerCase()}.</Alert>}
  </div>;
}

function NewRecordForm({client, object, first, resume, presets, context, onCancel, onSaved}: {client: ObjectsClient; object: ObjectDescription; first: boolean; resume?: StoredDraft; presets?: Presets; context: DraftContext; onCancel: () => void; onSaved: (record: ObjectRecord, next: AfterSave) => void}) {
  const chooser = useCreateChooser(object, first && !resume, context, resume);
  const newDraft = useMemo(() => crypto.randomUUID(), []);
  const chosen = chooser.resume;
  const draftKey = formDraftKey(object, undefined, context, chosen?.document.key.kind === 'create' ? chosen.document.key.draft : newDraft);
  return <>
    {chooser.offering && <CreateDraftChooser drafts={chooser.drafts} expiryDays={chooser.expiryDays} onContinue={chooser.choose} onStartNew={() => chooser.choose('new')} />}
    <RecordForm key={chosen?.meta.id ?? 'new'} focusFirst={!first || chosen !== undefined} client={client} object={object} presets={presets} draft={{key: draftKey, resume: chosen, parentName: context.parent?.name}} onCancel={onCancel} onSaved={onSaved} />
  </>;
}

/**
 * A draft opened from Drafts (ADR 0036 §8): read by id, with its parent
 * preset only while the member may still read the parent (§5).
 */
function useOpenedDraft(client: ObjectsClient, draftId?: string): {status: 'none' | 'loading' | 'gone'} | {status: 'ready'; draft: StoredDraft; presets?: Presets; context: DraftContext} {
  const runtime = useDrafts();
  const [state, setState] = useState<ReturnType<typeof useOpenedDraft>>(() => draftId ? {status: 'loading'} : {status: 'none'});
  useEffect(() => {
    if (!draftId) { setState({status: 'none'}); return; }
    if (runtime?.status !== 'ready') { setState({status: runtime ? 'gone' : 'none'}); return; }
    let cancelled = false;
    (async () => {
      const draft = await runtime.store.get(draftId).catch(() => null);
      if (cancelled) return;
      if (!draft) { setState({status: 'gone'}); return; }
      const key = draft.document.key;
      if (key.kind !== 'create' || !key.parent) { setState({status: 'ready', draft, context: key.kind === 'create' && key.action ? {action: {name: key.action, label: draft.document.action?.label ?? key.action}} : {}}); return; }
      const parent = key.parent;
      const action = key.action ? {name: key.action, label: draft.document.action?.label ?? key.action} : undefined;
      try {
        const record = await client.getRecord(parent.object, parent.id);
        if (!cancelled) setState({status: 'ready', draft, presets: {[parent.field]: {value: record.id, label: record.name}}, context: {parent: {...parent, name: record.name}, action}});
      } catch {
        // The parent is no longer readable: the form opens without it.
        if (!cancelled) setState({status: 'ready', draft, context: {parent: {...parent, name: ''}, action}});
      }
    })();
    return () => { cancelled = true; };
  }, [client, draftId, runtime]);
  return state;
}

type Draft = Record<string, DraftValue>;

/** Starts the inputs of preset fields at their preset, so the form shows what a save sends. */
function withValues(object: ObjectDescription, draft: Draft, values: Record<string, unknown> = {}): Draft {
  const next = {...draft};
  for (const [key, value] of Object.entries(values)) {
    if (key === 'name') next.name = typeof value === 'string' ? value : '';
    const field = object.fields.find(item => item.apiName === key);
    if (field) next[key] = toDraftValue(field, value);
  }
  return next;
}

/** Values a new record starts with, such as the parent of a related record (ADR 0032). */
export type Presets = Record<string, {value: string; label: string}>;

function initialDraft(object: ObjectDescription, record?: ObjectRecord, presets: Presets = {}): Draft {
  const draft: Draft = {name: record?.name ?? ''};
  for (const field of editableFields(object)) {
    const preset = record ? undefined : presets[field.apiName];
    const value = preset ? preset.value : record ? record.values[field.apiName] : field.options.find(option => option.default)?.value;
    draft[field.apiName] = toDraftValue(field, value);
  }
  return draft;
}

export const inputTypes: Partial<Record<ObjectField['type'], string>> = {email: 'email', phone: 'tel', url: 'url', number: 'number', currency: 'number', percent: 'number', date: 'date', date_time: 'datetime-local'};

/** A lookup picker over the records the field may point at: those the member sees that meet its filter (ADR 0028). */
function LookupInput({client, objectApiName, field, target, recordId, value, currentName, error, onChange}: {client: ObjectsClient; objectApiName: string; field: ObjectField; target?: string; recordId?: string; value: string; currentName?: string; error?: string; onChange: (value: string, name?: string) => void}) {
  const [options, setOptions] = useState<Load<RecordLink[]>>({status: 'loading'});
  const [search, setSearch] = useState('');
  const [more, setMore] = useState(false);
  useEffect(() => {
    const controller = new AbortController();
    // Waits for typing to pause before asking again.
    const timer = setTimeout(() => {
      client.lookupCandidates(objectApiName, field.apiName, search, controller.signal, target, recordId)
        .then(page => { if (!controller.signal.aborted) { setOptions({status: 'ready', value: page.records}); setMore(page.nextCursor !== null); } })
        .catch(reason => { if (!controller.signal.aborted) setOptions(failed(reason)); });
    }, search ? 250 : 0);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [client, objectApiName, field.apiName, search, target, recordId]);
  if (options.status !== 'ready' && options.status !== 'loading') {
    return <TextField label={field.label} required={field.required} value={value} error={error} description="Enter the record ID; the related records could not be listed." onChange={event => onChange(event.target.value)} />;
  }
  const records = options.status === 'ready' ? options.value : [];
  const known = records.some(record => record.id === value);
  const notes = [field.lookupFilter ? 'Only records that meet this field’s filter are listed.' : '', more ? 'Search to find records not listed.' : ''].filter(Boolean).join(' ');
  return <div className="object-lookup">
    <TextField label={`Search ${field.label.toLowerCase()}`} type="search" value={search} onChange={event => setSearch(event.target.value)} />
    <Select label={field.label} required={field.required} value={value} error={error} description={options.status === 'loading' ? 'Loading records…' : notes || undefined} onChange={event => onChange(event.target.value, records.find(record => record.id === event.target.value)?.name ?? (event.target.value === value ? currentName : undefined))}>
      <option value="">None</option>
      {!known && value && <option value={value}>{currentName ?? `Current record (${value})`}</option>}
      {records.map(record => <option key={record.id} value={record.id}>{record.name}</option>)}
    </Select>
  </div>;
}

/**
 * A related-to picker (ADR 0033): choose one of the objects the field allows,
 * then one of its records the member sees. Changing the object clears the
 * value, since a record belongs to one object.
 */
function RelatedToInput({client, objectApiName, field, recordId, value, currentName, currentObject, error, onChange}: {client: ObjectsClient; objectApiName: string; field: ObjectField; recordId?: string; value: string; currentName?: string; currentObject?: string; error?: string; onChange: (value: string, name?: string, object?: string) => void}) {
  const allowed = field.referenceObjects ?? [];
  // A value to an object taken out of the allowlist is kept and shown as is.
  const [target, setTarget] = useState(() => currentObject ?? allowed[0] ?? '');
  const [labels, setLabels] = useState<Record<string, string>>({});
  useEffect(() => {
    const controller = new AbortController();
    // Labels are a nicety: API names stand in when they cannot be loaded.
    client.listObjects(controller.signal)
      .then(value => { if (!controller.signal.aborted) setLabels(Object.fromEntries(value.objects.map(object => [object.apiName, object.label]))); })
      .catch(() => undefined);
    return () => controller.abort();
  }, [client]);
  const choices = target && !allowed.includes(target) ? [target, ...allowed] : allowed;
  const objectLabel = (apiName: string) => labels[apiName] ?? apiName;
  return <fieldset className="object-related-to">
    <legend>{field.label}</legend>
    <Select label={`${field.label}: object`} value={target} onChange={event => { setTarget(event.target.value); if (value) onChange(''); }}>
      {choices.map(apiName => <option key={apiName} value={apiName}>{objectLabel(apiName)}</option>)}
    </Select>
    {target && <LookupInput key={target} client={client} objectApiName={objectApiName} field={{...field, label: `${field.label}: ${objectLabel(target)}`}} target={target} recordId={recordId} value={value} currentName={target === currentObject ? currentName : undefined} error={error} onChange={(next, name) => onChange(next, name, target)} />}
  </fieldset>;
}

/**
 * The values a save sends. Edits send only what changed, so untouched values
 * are never re-checked, and a new record leaves empty fields out. An action's
 * presets (ADR 0032) go with every save, but a shown preset field always sends
 * what the member submitted, even unchanged or empty, so their input wins.
 */
export function valuesToSend({record, draft, initial, shown, showsName, always: given = {}, writable = () => true}: {record: boolean; draft: Draft; initial: Draft; shown: readonly ObjectField[]; showsName: boolean; always?: Record<string, unknown>; writable?: (apiName: string) => boolean}): Record<string, unknown> {
  // Nothing the member may not change is ever sent (G5), whatever an action presets.
  const always = Object.fromEntries(Object.entries(given).filter(([apiName]) => writable(apiName)));
  const overrides = (apiName: string) => Object.prototype.hasOwnProperty.call(always, apiName);
  const values: Record<string, unknown> = {};
  if (showsName && (!record || draft.name !== initial.name || overrides('name'))) values.name = typeof draft.name === 'string' ? draft.name.trim() : '';
  for (const field of shown) {
    if (!writable(field.apiName)) continue;
    const value = draft[field.apiName];
    if (record && !overrides(field.apiName) && JSON.stringify(value) === JSON.stringify(initial[field.apiName])) continue;
    const apiValue = toApiValue(field, value ?? '');
    if (!record && apiValue === null && !overrides(field.apiName)) continue;
    values[field.apiName] = apiValue;
  }
  return {...always, ...values};
}

/** What to do once a record is saved: close the form, or start a new record. */
export type AfterSave = 'close' | 'new';

/** What a form drafts into (ADR 0036): its key, a draft chosen to continue, and what the draft names. */
export type FormDraft = {key: DraftKey; resume?: StoredDraft; parentName?: string; action?: {name: string; label: string}};

/** The create and edit form, built from field metadata, with Save, Save & New and Cancel. */
export function RecordForm({client, object, record, presets = {}, only, always, changes, offerNew = true, run, onCancel, onSaved, onSavingChange, focusFirst = false, draft: drafting, cancelRef}: {client: ObjectsClient; object: ObjectDescription; record?: ObjectRecord; presets?: Presets; only?: readonly string[]; always?: Record<string, unknown>; changes?: Record<string, unknown>; offerNew?: boolean; run?: string; onCancel: () => void; onSaved: (record: ObjectRecord, next: AfterSave) => void; onSavingChange?: (saving: boolean) => void; focusFirst?: boolean; draft?: FormDraft; cancelRef?: React.MutableRefObject<(() => void) | null>}) {
  // The record the form edits: the one it opened with, or the current one a restored draft re-read (ADR 0036 §6).
  const [base, setBase] = useState(record);
  // Where the form started, with presets and defaults: a draft keeps only what differs from it.
  const start = useRef<Draft>(withValues(object, initialDraft(object, record, presets), always));
  // `changes` open the form already changed (a closing value chosen on the path, ADR 0037 §2): they differ
  // from the start, so a draft keeps them and resuming it restores them.
  const [draft, setDraft] = useState<Draft>(() => withValues(object, start.current, changes));
  const [lookupNames, setLookupNames] = useState<Record<string, string>>({});
  const [chosenObjects, setChosenObjects] = useState<Record<string, string>>({});
  const [saving, setSavingState] = useState(false);
  const setSaving = (value: boolean) => { setSavingState(value); onSavingChange?.(value); };
  const [issues, setIssues] = useState<ValidationIssue[]>([]);
  const [error, setError] = useState('');
  const [cancelling, setCancelling] = useState(false);
  // Both buttons submit the form; the one pressed says what comes next.
  const next = useRef<AfterSave>('close');
  const initial = useMemo(() => initialDraft(object, base), [object, base]);
  const t = useT();
  const issueFor = (field: string) => { const issue = issues.find(item => item.field === field); return issue ? issueMessage(issue, t) : undefined; };
  // A quick action (ADR 0032) asks only for its fields; a parent preset stays visible, read-only.
  // A composed name (ADR 0035 G17) or a numbered one (ADR 0045 E4) is the engine's to write.
  const showsName = (!only || only.includes('name')) && !engineNamed(object);
  const shown = editableFields(object).filter(field => !only || only.includes(field.apiName) || (!record && presets[field.apiName] !== undefined && holdsReference(field.type)));
  // A field shown only for some picklist values follows the value being edited (ADR 0045 E5);
  // hidden, it is neither shown nor sent, and keeps what it holds.
  const visible = shown.filter(field => isShown(object, field, apiName => draft[apiName]));

  const latest = useRef({draft, base, lookupNames, chosenObjects});
  latest.current = {draft, base, lookupNames, chosenObjects};
  const startedAt = useRef(Date.now());
  const types = useMemo(() => ({name: 'text', ...Object.fromEntries(object.fields.map(field => [field.apiName, field.type]))}), [object]);
  const build = (): DraftDocument | null => {
    if (!drafting) return null;
    const current = latest.current;
    return {
      format: 1,
      key: drafting.key,
      object: object.apiName,
      objectLabel: object.label,
      record: current.base ? {id: current.base.id, version: current.base.version, name: current.base.name} : undefined,
      parentName: drafting.parentName,
      action: drafting.action,
      fields: changedFields(start.current, current.draft, types, current.lookupNames, current.chosenObjects),
      startedAt: startedAt.current,
      changedAt: Date.now(),
    };
  };
  const apply = (restored: Restored) => {
    if (restored.record) {
      setBase(restored.record);
      start.current = withValues(object, initialDraft(object, restored.record), always);
      setDraft({...start.current, ...restored.values});
    } else {
      setDraft(current => ({...current, ...restored.values}));
    }
    setLookupNames(restored.lookupNames);
    setChosenObjects(restored.relatedObjects);
  };
  const autosave = useFormDraft({client, draftKey: drafting?.key ?? null, resume: drafting?.resume, build, apply, only});
  const set = (key: string, value: Draft[string]) => { setDraft(current => ({...current, [key]: value})); autosave.changed(); };
  const setReference = (key: string, value: string, name?: string, chosenObject?: string) => {
    setLookupNames(current => { const {[key]: _, ...rest} = current; return name ? {...rest, [key]: name} : rest; });
    if (chosenObject) setChosenObjects(current => ({...current, [key]: chosenObject}));
    set(key, value);
  };

  // Cancel or Escape with a saved draft asks whether to keep it (ADR 0036 §8).
  const requestCancel = () => {
    if (saving) return;
    void (async () => {
      if (autosave.phase.kind === 'active') {
        await autosave.flush();
        if (autosave.saved) { setCancelling(true); return; }
      }
      onCancel();
    })();
  };
  if (cancelRef) cancelRef.current = requestCancel;

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setIssues([]);
    setError('');
    setCancelling(false);
    // The draft is written first, so a failed save keeps everything typed.
    await autosave.flush();
    try {
      // Field-level security (G5): only fields the member may change are sent, and a preset to a field they may not set is left out.
      const sent = valuesToSend({record: !!base, draft, initial, shown: visible.filter(canEditField), showsName, always, writable: apiName => canSetField(object, apiName)});
      // An action that runs through its own route sends only the fields it asks for: the server sets its presets.
      const asked = Object.fromEntries(Object.entries(sent).filter(([apiName]) => (only ?? []).includes(apiName) && !(always && Object.prototype.hasOwnProperty.call(always, apiName))));
      const saved = base && run ? await client.runQuickAction(object.apiName, base.id, run, base.version, asked) : base ? await client.updateRecord(object.apiName, base.id, base.version, sent) : await client.createRecord(object.apiName, sent);
      // Saving is the normal create or update; the draft goes once it succeeds.
      await autosave.clear();
      onSaved(saved, next.current);
    } catch (reason) {
      if (reason instanceof ObjectsApiError && reason.reason === 'invalid' && reason.issues.length) {
        setIssues(reason.issues);
        setError('Some values need attention.');
        // A part of an address this version carried and the engine refuses is left out, so the next save goes through.
        setDraft(current => withoutUnkeptAddressParts(object.fields, current, reason.issues));
      } else if (reason instanceof ObjectsApiError && reason.code === 'records.field_not_writable') {
        setIssues(reason.issues);
        setError('You may not change some of these fields.');
      } else if (reason instanceof ObjectsApiError && reason.code === 'records.duplicate_value') {
        setError('Another record already uses one of these unique values.');
      } else if (reason instanceof ObjectsApiError && reason.code === 'records.version_conflict') {
        setError('Someone changed this record since you opened it. Reload it to see their changes.');
      } else if (reason instanceof ObjectsApiError && reason.code === 'quick_actions.not_offered') {
        setError(t('objects.action.not_offered'));
      } else {
        setError(reason instanceof Error ? reason.message : 'The record could not be saved.');
      }
    } finally {
      setSaving(false);
    }
  };

  const phase = autosave.phase;
  return <form className="object-form" onSubmit={event => void submit(event)} noValidate aria-busy={saving || undefined}>
    {phase.kind === 'prompt' && <RestorePrompt draft={phase.draft} notices={phase.notices} expiryDays={autosave.expiryDays} onRestore={() => void autosave.restore()} onDiscard={() => void autosave.discard()} />}
    {phase.kind === 'restoring' && <Skeleton label="Restoring your draft" lines={2} />}
    <DraftMessages message={autosave.message} dropped={autosave.dropped} />
    {phase.kind === 'blocked' && <BlockedDraft onKeep={autosave.keepBlocked} onDiscard={() => void autosave.discard()} />}
    {error && <Alert variant="danger" title={error}>{issues.length > 0 && <ul>{issues.map(issue => <li key={`${issue.field}-${issue.code}-${issue.detail}`}>{issue.field === 'record' ? issueMessage(issue, t) : <>{object.fields.find(field => field.apiName === issue.field)?.label ?? (issue.field === 'name' ? object.nameLabel : issue.field)}: {issueMessage(issue, t)}</>}</li>)}</ul>}</Alert>}
    {showsName && <TextField label={object.nameLabel} required autoFocus={focusFirst} value={String(draft.name ?? '')} error={issueFor('name')} maxLength={255} onChange={event => set('name', event.target.value)} />}
    {visible.map(field => <FieldControl key={field.apiName} client={client} object={object} field={field} value={draft[field.apiName]} error={issueFor(field.apiName)} related={record?.related ?? {}} preset={record ? undefined : presets[field.apiName]} base={base} currentName={lookupNames[field.apiName] ?? base?.related[String(draft[field.apiName] ?? '')]} currentObject={chosenObjects[field.apiName] ?? base?.relatedObjects?.[String(draft[field.apiName] ?? '')]} onSet={next => set(field.apiName, next)} onReference={(next, name, chosen) => setReference(field.apiName, next, name, chosen)} />)}
    {cancelling
      ? <CancelChoice onKeep={() => { setCancelling(false); onCancel(); }} onDiscard={() => void autosave.discard().then(() => { setCancelling(false); onCancel(); })} onBack={() => setCancelling(false)} />
      : <div className="object-page__actions">
        <Button type="submit" loading={saving} onClick={() => { next.current = 'close'; }}>Save</Button>
        {offerNew && object.access.create && <Button type="submit" variant="secondary" disabled={saving} onClick={() => { next.current = 'new'; }}>Save &amp; New</Button>}
        <Button type="button" variant="quiet" onClick={requestCancel} disabled={saving}>Cancel</Button>
      </div>}
    {(phase.kind === 'active' || phase.kind === 'unavailable') && <DraftStatus state={autosave.state} unavailable={phase.kind === 'unavailable'} maxDrafts={autosave.maxDrafts} />}
    {autosave.state.kind === 'failed' && autosave.state.reason === 'other_tab' && <Button type="button" size="small" variant="secondary" onClick={() => void autosave.takeOver()}>Take over here</Button>}
    {base && <p className="object-form__meta"><Badge variant="neutral">Version {base.version}</Badge></p>}
  </form>;
}

/** One field's input on a create or edit form, built from its metadata. */
export function FieldControl({client, object, field, value, error, related = {}, preset, base, currentName, currentObject, address, onSet, onReference}: {client: ObjectsClient; object: ObjectDescription; field: ObjectField; value: Draft[string] | undefined; error?: string; related?: Record<string, string>; preset?: {value: string; label: string}; base?: ObjectRecord; currentName?: string; currentObject?: string; address?: {defaultCountry?: string; position?: boolean; find?: boolean; countryChosen?: boolean; onCountryChosen?: () => void}; onSet: (value: Draft[string]) => void; onReference: (value: string, name?: string, object?: string) => void}) {
  const t = useT();
  if (!canEditField(field)) return <TextField label={field.label} value={formatValue(field, toApiValue(field, value ?? ''), related)} readOnly description="You can see this field but not change it." error={error} />;
  if (field.type === 'boolean') return <label className="object-checkbox"><input type="checkbox" checked={value === true} onChange={event => onSet(event.target.checked)} />{field.label}{error && <span className="ui-field__error">{error}</span>}</label>;
  if (field.type === 'picklist') return <Select label={field.label} required={field.required} value={String(value ?? '')} error={error} onChange={event => onSet(event.target.value)}>
    <option value="">None</option>
    {field.options.filter(option => option.active || option.value === value).map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
  </Select>;
  if (field.type === 'multi_picklist') return <fieldset className="object-multi"><legend>{field.label}</legend>
    {field.options.filter(option => option.active).map(option => <label key={option.value} className="object-checkbox"><input type="checkbox" checked={Array.isArray(value) && value.includes(option.value)} onChange={event => onSet(event.target.checked ? [...(Array.isArray(value) ? value : []), option.value] : (Array.isArray(value) ? value : []).filter(item => item !== option.value))} />{option.label}</label>)}
    {error && <span className="ui-field__error">{error}</span>}
  </fieldset>;
  if (preset && holdsReference(field.type)) return <TextField label={field.label} value={preset.label} readOnly description={`Set to ${preset.label}.`} />;
  if (field.type === 'master_detail' && base) return <TextField label={field.label} value={base.related[String(value ?? '')] ?? String(value ?? '')} readOnly description="A record stays with its master." />;
  if (field.type === 'related_to') return <RelatedToInput key={`${field.apiName}-${currentObject ?? ''}`} client={client} objectApiName={object.apiName} field={field} recordId={base?.id} value={String(value ?? '')} currentName={currentName} currentObject={currentObject} error={error} onChange={onReference} />;
  if (isReference(field.type)) return <LookupInput client={client} objectApiName={object.apiName} field={field} recordId={base?.id} value={String(value ?? '')} currentName={currentName} error={error} onChange={(next, name) => onReference(next, name)} />;
  if (field.type === 'long_text') return <div className="ui-field">
    <label className="ui-field__label" htmlFor={`field-${field.apiName}`}>{field.label}</label>
    <textarea id={`field-${field.apiName}`} className="ui-field__control object-textarea" required={field.required} value={String(value ?? '')} aria-invalid={error ? true : undefined} onChange={event => onSet(event.target.value)} />
    {error && <span className="ui-field__error">{error}</span>}
  </div>;
  if (field.type === 'address') return <AddressInput label={field.label} required={field.required} value={value} error={error} defaultCountry={address?.defaultCountry} countryChosen={address?.countryChosen} onCountryChosen={address?.onCountryChosen} position={address?.position} find={address?.find} onChange={next => onSet(next)} />;
  if (field.type === 'text_list') {
    const tags = splitTextListDraft(value ?? []);
    return <TagInput label={field.label} required={field.required} values={tags.values} text={tags.text} error={error} max={TEXT_LIST_MAX_VALUES} maxLength={TEXT_LIST_MAX_CHARS} description={`Press Enter after each value. Up to ${TEXT_LIST_MAX_VALUES}, of up to ${TEXT_LIST_MAX_CHARS} characters each.`} onChange={(next, text) => onSet(textListDraft(next, text))} />;
  }
  if (field.type === 'phone') return <PhoneInput client={client} objectApiName={object.apiName} field={field.apiName} label={field.label} required={field.required} value={String(value ?? '')} error={error} description={field.unique ? t('objects.field.must_be_unique') : undefined} onChange={next => onSet(next)} />;
  return <TextField label={field.label} type={inputTypes[field.type] ?? 'text'} step={field.type === 'currency' ? '0.01' : field.type === 'number' || field.type === 'percent' ? 'any' : undefined} required={field.required} value={String(value ?? '')} error={error} description={field.unique ? t('objects.field.must_be_unique') : undefined} onChange={event => onSet(event.target.value)} />;
}

/** Why a path move was not saved, in words the member can act on. */
function pathProblem(reason: unknown, fieldLabel: string): string {
  if (reason instanceof ObjectsApiError) {
    if (reason.reason === 'conflict') return 'This record changed since you opened it. Reload it to see the latest, then try again.';
    // A validation rule may need other values for this step: its message says which.
    if (reason.reason === 'invalid') return reason.issues.map(issue => issue.detail).filter(Boolean).join(' ') || `${fieldLabel} could not be changed: the record needs other values first. Use Edit to see them.`;
    if (reason.reason === 'denied') return `You do not have permission to change ${fieldLabel.toLowerCase()}.`;
  }
  return reason instanceof Error ? reason.message : `${fieldLabel} could not be changed.`;
}
