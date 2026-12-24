import {useEffect, useRef, useState, type RefObject} from 'react';
import {Alert, Button, EmptyState, Skeleton} from '../components/ui';
import {referenceTargets, type ObjectsClient} from '../objects/api';
import {useT} from '../i18n';
import {formatLocale} from '../i18n/format';
import {addressLines, type AddressValue} from '../objects/address';
import {formatDraftTime} from './components';
import {draftIdPattern, draftTitle, planRestore} from './model';
import {useDrafts} from './runtime';
import {expiresAt, expiresSoon, type DraftNotices, type KeptValue, type StoredDraft} from './types';
import './drafts.css';

export const draftsRoute = '/drafts';

/** `kept`: a record's unsent edits the device kept when the member lost it (ADR 0041 §8). */
export type DraftAvailability = 'available' | 'conflicts' | 'unavailable' | 'checking' | 'kept';

type Row = {draft: StoredDraft; state: DraftAvailability; objectLabel: string};

/** Ids as the record API spells them; anything else never reaches a query. */
const safeId = (id: string) => /^[A-Za-z0-9]+$/.test(id);

/**
 * Checks the listed drafts in the background (ADR 0036 §8): one describe
 * and one query per object for the listed record ids, then a full restore
 * check only for records that changed since the draft started.
 */
export async function checkAvailability(client: ObjectsClient, drafts: readonly StoredDraft[]): Promise<Map<string, {state: DraftAvailability; objectLabel?: string}>> {
  const result = new Map<string, {state: DraftAvailability; objectLabel?: string}>();
  const byObject = new Map<string, StoredDraft[]>();
  for (const draft of drafts) {
    // A kept draft's record left the device; it is never looked up or restored.
    if (draft.document.key.kind === 'kept') continue;
    byObject.set(draft.document.object, [...(byObject.get(draft.document.object) ?? []), draft]);
  }
  for (const [object, group] of byObject) {
    let label: string | undefined;
    let canCreate = false;
    let canEdit = false;
    try {
      const description = await client.describe(object);
      label = description.label;
      canCreate = description.access.create;
      canEdit = description.access.edit;
    } catch {
      for (const draft of group) result.set(draft.meta.id, {state: 'unavailable'});
      continue;
    }
    const ids = [...new Set(group.flatMap(draft => draft.document.key.kind === 'create' || draft.document.key.kind === 'kept' ? [] : [draft.document.key.record]))].filter(safeId);
    const versions = new Map<string, number>();
    let queried = ids.length === 0;
    if (ids.length) {
      try {
        const rows = await client.query(`SELECT id, version FROM ${object} WHERE id IN (${ids.map(id => `'${id}'`).join(', ')})`, {includeArchived: true});
        for (const row of rows.rows) if (typeof row.id === 'string' && typeof row.version === 'number') versions.set(row.id, row.version);
        queried = true;
      } catch {
        queried = false;
      }
    }
    for (const draft of group) {
      const key = draft.document.key;
      if (key.kind === 'create') { result.set(draft.meta.id, {state: canCreate ? 'available' : 'unavailable', objectLabel: label}); continue; }
      if (key.kind === 'kept') continue;
      if (!canEdit || (queried && !versions.has(key.record))) { result.set(draft.meta.id, {state: 'unavailable', objectLabel: label}); continue; }
      const version = versions.get(key.record);
      if (queried && version === draft.document.record?.version) { result.set(draft.meta.id, {state: 'available', objectLabel: label}); continue; }
      try {
        const plan = await planRestore(client, draft.document);
        result.set(draft.meta.id, {state: plan.status === 'conflicts' ? 'conflicts' : plan.status === 'unavailable' ? 'unavailable' : 'available', objectLabel: label});
      } catch {
        result.set(draft.meta.id, {state: 'available', objectLabel: label});
      }
    }
  }
  return result;
}

/** Where Open takes a draft: its record's form, or a new-record form that continues it. */
export function draftRoute(draft: StoredDraft): string {
  const key = draft.document.key;
  const object = `/o/${encodeURIComponent(draft.document.object)}`;
  const id = encodeURIComponent(draft.meta.id);
  if (key.kind === 'create') return `${object}/new?draft=${id}`;
  // A kept draft has no form to open; the Drafts list shows it.
  if (key.kind === 'kept') return draftsRoute;
  return `${object}/${encodeURIComponent(key.record)}?draft=${id}`;
}

/** Words a kept value is shown with: Yes and No, and what a reference to another record reads as. */
export type KeptWords = {yes: string; no: string; record: string};

const referenceTypes = new Set(['lookup', 'master_detail', 'related_to']);

/** How many references one load of the Drafts page resolves; the rest read "A record". */
const REFERENCE_NAMES_MAX = 50;

/**
 * The names of the records that handed-back values point to (ADR 0024 §3),
 * by draft and field, read through the client as the member: the record is
 * still theirs and so is the field, so a name they may read is shown, and a
 * target they cannot read (or one the device does not hold) stays "A
 * record". Only for `not_writable` drafts: a record that left keeps none.
 */
export async function returnedReferenceNames(client: ObjectsClient, drafts: readonly StoredDraft[]): Promise<Map<string, Record<string, string>>> {
  const result = new Map<string, Record<string, string>>();
  const targets = new Map<string, Promise<string[]>>();
  const names = new Map<string, Promise<string | null>>();
  let asked = 0;
  for (const draft of drafts) {
    const kept = draft.document.kept;
    if (draft.document.key.kind !== 'kept' || kept?.reason !== 'not_writable') continue;
    for (const [field, value] of Object.entries(kept.values)) {
      const id = value.value;
      if (!referenceTypes.has(value.type) || typeof id !== 'string' || !safeId(id)) continue;
      const object = draft.document.object;
      const fieldKey = `${object} ${field}`;
      if (!targets.has(fieldKey)) {
        targets.set(fieldKey, client.describe(object).then(description => {
          const found = description.fields.find(candidate => candidate.apiName === field);
          return found ? referenceTargets(found) : [];
        }).catch(() => []));
      }
      const candidates = await targets.get(fieldKey) ?? [];
      let name: string | null = null;
      for (const target of candidates) {
        const nameKey = `${target} ${id}`;
        if (!names.has(nameKey)) {
          if (asked >= REFERENCE_NAMES_MAX) break;
          asked += 1;
          names.set(nameKey, client.getRecord(target, id).then(record => record.isDeleted ? null : record.name).catch(() => null));
        }
        name = await names.get(nameKey) ?? null;
        if (name) break;
      }
      if (name) result.set(draft.meta.id, {...result.get(draft.meta.id), [field]: name});
    }
  }
  return result;
}

/** A kept value longer than this scrolls in its own box, so one long text never buries the card's buttons; Copy text takes all of it. */
const LONG_VALUE = 600;

/** A date the record API writes as `YYYY-MM-DD`, in the member's format, never shifted by the time zone. */
function keptDate(value: string, locale: string): string {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return value;
  const date = new Date(Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3])));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleDateString(locale, {day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC'});
}

/**
 * A kept value as plain text, formatted by the type it was kept with (ADR
 * 0036 §5): dates and times in the member's format, picklist values by
 * their labels, an address by its lines. A reference shows as "A record":
 * the device keeps no name for it, and reading the server's copy would show
 * what the member may no longer see. Never markup.
 */
export function keptText(kept: Pick<KeptValue, 'type' | 'value' | 'options'>, words: KeptWords, locale = formatLocale()): string {
  const {type, value, options} = kept;
  if (value === null || value === undefined || value === '') return '';
  if (referenceTypes.has(type)) return words.record;
  if (typeof value === 'boolean') return value ? words.yes : words.no;
  if (type === 'date' && typeof value === 'string') return keptDate(value, locale);
  if (type === 'date_time' && typeof value === 'string') {
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? value : date.toLocaleString(locale, {dateStyle: 'medium', timeStyle: 'short'});
  }
  if ((type === 'picklist' || type === 'multi_picklist') && (typeof value === 'string' || Array.isArray(value))) {
    const chosen = Array.isArray(value) ? value : [value];
    return chosen.map(item => typeof item === 'string' ? options?.[item] ?? item : '').filter(Boolean).join(', ');
  }
  if (type === 'address' && typeof value === 'object' && !Array.isArray(value)) {
    const parts = Object.fromEntries(Object.entries(value as Record<string, unknown>).filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
    return addressLines(parts as AddressValue, locale).join(', ');
  }
  if (typeof value === 'string') return value;
  if (typeof value === 'number') return value.toLocaleString(locale);
  if (Array.isArray(value)) return value.map(item => keptText({type: 'text', value: item}, words, locale)).filter(Boolean).join(', ');
  return '';
}

/**
 * Unsent edits kept when a record left the device (ADR 0041 §8), or handed
 * back because the member may no longer change those fields (ADR 0024 §3):
 * only what the member typed, to copy and discard. A record that is still
 * theirs to read is one tap away.
 */
function KeptDraft({draft, objectLabel, expiryDays, failed, names, onDiscard, onCopied, onNavigate}: {draft: StoredDraft; objectLabel: string; expiryDays: number; failed: boolean; names?: Record<string, string>; onDiscard: () => Promise<boolean>; onCopied: (copied: boolean) => void; onNavigate: (route: string) => void}) {
  const t = useT();
  const [confirming, setConfirming] = useState(false);
  const returned = draft.document.kept?.reason === 'not_writable';
  const key = draft.document.key;
  const recordRoute = returned && key.kind === 'kept' && safeId(key.record) ? `/o/${encodeURIComponent(draft.document.object)}/${encodeURIComponent(key.record)}` : null;
  const headingId = `kept-draft-${draft.meta.id}`;
  const confirmId = `kept-draft-confirm-${draft.meta.id}`;
  const values = Object.entries(draft.document.kept?.values ?? {});
  const words: KeptWords = {yes: t('drafts.kept.yes'), no: t('drafts.kept.no'), record: t('drafts.kept.a_record')};
  const label = (field: string, kept: {label: string | null}) => kept.label ?? (field === 'name' ? t('drafts.kept.name') : t('drafts.kept.notes'));
  // A reference reads by the name read for it, when there is one.
  const shown = (field: string, kept: KeptValue) => (referenceTypes.has(kept.type) && kept.value ? names?.[field] : undefined) ?? (keptText(kept, words) || t('drafts.kept.empty'));
  const copy = async () => {
    const text = values.map(([field, kept]) => `${label(field, kept)}: ${shown(field, kept)}`).join('\n');
    try {
      await navigator.clipboard.writeText(text);
      onCopied(true);
    } catch {
      onCopied(false);
    }
  };
  const changedAt = draft.meta.changedAt;
  const today = new Date(changedAt).toDateString() === new Date().toDateString();
  const time = new Date(changedAt).toLocaleTimeString(formatLocale(), {hour: '2-digit', minute: '2-digit'});
  const day = (at: number) => new Date(at).toLocaleDateString(formatLocale(), {day: 'numeric', month: 'short'});
  const kept = today ? t('drafts.kept.when', {time}) : t('drafts.kept.when_date', {date: `${day(changedAt)}, ${time}`});
  const expires = expiresSoon(changedAt, expiryDays) ? t('drafts.page.expires_tomorrow') : t('drafts.kept.expires', {date: day(expiresAt(changedAt, expiryDays))});
  return <section className="kept-draft" aria-labelledby={headingId}>
    <h2 id={headingId} tabIndex={-1}>{returned ? t('drafts.returned.title', {object: objectLabel}) : t('drafts.kept.title', {object: objectLabel})}</h2>
    <p className="kept-draft__meta">{kept} · {expires}</p>
    <p>{returned ? t('drafts.returned.help') : t('drafts.kept.help')}</p>
    <dl className="kept-draft__values">
      {values.map(([field, kept]) => {
        const text = shown(field, kept);
        const long = text.length > LONG_VALUE;
        return <div key={field}>
          <dt id={`${headingId}-${field}`}>{label(field, kept)}</dt>
          {/* The whole value stays; a long one scrolls, and the keyboard reaches it. */}
          <dd className={long ? 'kept-draft__long' : undefined} tabIndex={long ? 0 : undefined} role={long ? 'group' : undefined} aria-labelledby={long ? `${headingId}-${field}` : undefined}>{text}</dd>
        </div>;
      })}
    </dl>
    {failed && <Alert variant="danger" title={t('drafts.page.discard_failed')} />}
    {confirming
      ? <div className="object-confirm" role="alertdialog" aria-labelledby={confirmId}>
        <p id={confirmId}><strong>{returned ? t('drafts.returned.discard_confirm', {object: objectLabel}) : t('drafts.kept.discard_confirm', {object: objectLabel})}</strong> {t('drafts.page.cannot_undo')}</p>
        <div className="draft-actions draft-actions--roomy">
          <Button type="button" variant="danger" autoFocus onClick={() => void onDiscard().then(done => { if (!done) setConfirming(false); })}>{t('drafts.kept.discard')}</Button>
          <Button type="button" variant="secondary" onClick={() => setConfirming(false)}>{t('common.cancel')}</Button>
        </div>
      </div>
      : <div className="draft-actions draft-actions--roomy">
        {recordRoute && <Button type="button" variant="secondary" onClick={() => onNavigate(recordRoute)}>{t('drafts.returned.open')}</Button>}
        <Button type="button" variant="secondary" onClick={() => void copy()}>{t('drafts.kept.copy')}</Button>
        <Button type="button" variant="danger" aria-label={returned ? t.accessibleName('drafts.returned.discard_named', {object: objectLabel}) : t.accessibleName('drafts.kept.discard_named', {object: objectLabel})} onClick={() => setConfirming(true)}>{t('drafts.kept.discard')}</Button>
      </div>}
  </section>;
}

/** On a record page: a change the member made to this record was handed back, not sent (ADR 0024 §3), with the way to what they typed. */
export function ReturnedEditsNotice({draft, onNavigate}: {draft: StoredDraft | undefined; onNavigate: (route: string) => void}) {
  const t = useT();
  if (!draft) return null;
  const count = Object.keys(draft.document.kept?.values ?? {}).length;
  return <div className="returned-notice">
    <Alert variant="warning" title={t('drafts.record.returned_title', {count})}>
      <p>{t('drafts.record.returned_body', {count})}</p>
      <Button type="button" variant="secondary" onClick={() => onNavigate(`${draftsRoute}?draft=${encodeURIComponent(draft.meta.id)}`)}>{t('drafts.record.returned_see')}</Button>
    </Alert>
  </div>;
}

/** The member's drafts in this workspace, from the user menu (ADR 0036 §8). */
/** `focusDraft` names a draft to bring into view and focus once listed, as a link from another page does (`/drafts?draft=`). */
export function DraftsPage({client, onNavigate, headingRef, focusDraft}: {client: ObjectsClient; onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>; focusDraft?: string}) {
  const t = useT();
  const runtime = useDrafts();
  const [rows, setRows] = useState<Row[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [notices, setNotices] = useState<DraftNotices>({expired: 0, dropped: 0});
  const [confirmAll, setConfirmAll] = useState(false);
  const [announcement, setAnnouncement] = useState('');
  const [refresh, setRefresh] = useState(0);
  const [discardFailed, setDiscardFailed] = useState<string | null>(null);
  // Names of the records handed-back values point to, by draft and field.
  const [referenceNames, setReferenceNames] = useState<Map<string, Record<string, string>>>(new Map());
  useEffect(() => { document.title = `${t('drafts.page.title')} - Limiara`; }, [t]);
  useEffect(() => {
    if (runtime?.status !== 'ready') return;
    let cancelled = false;
    (async () => {
      try {
        await runtime.store.sweep(runtime.contribution.expiryDays);
        const drafts = await runtime.store.list();
        const seen = await runtime.store.takeNotices();
        if (cancelled) return;
        if (refresh === 0) setNotices(seen);
        setRows(drafts.map(draft => ({draft, state: draft.document.key.kind === 'kept' ? 'kept' : 'checking', objectLabel: draft.document.objectLabel})));
        const states = await checkAvailability(client, drafts);
        if (cancelled) return;
        setRows(drafts.map(draft => {
          if (draft.document.key.kind === 'kept') return {draft, state: 'kept', objectLabel: draft.document.objectLabel};
          const found = states.get(draft.meta.id);
          return {draft, state: found?.state ?? 'available', objectLabel: found?.objectLabel ?? draft.document.objectLabel};
        }));
        // Never a failure of the page: a name that cannot be read stays "A record".
        const found = await returnedReferenceNames(client, drafts).catch(() => new Map<string, Record<string, string>>());
        if (!cancelled) setReferenceNames(found);
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();
    return () => { cancelled = true; };
  }, [client, runtime, refresh]);

  // Each draft a link names is focused once, after the list loads, so it
  // follows the shell's focus on the page heading; a later link focuses its
  // own while the page stays open. A link with no draft, or with text that
  // is no draft's id, focuses nothing and clears the notice.
  const focusedFor = useRef<string | undefined>(undefined);
  const [focusMissing, setFocusMissing] = useState(false);
  const focusId = focusDraft !== undefined && draftIdPattern.test(focusDraft) ? focusDraft : undefined;
  useEffect(() => {
    if (focusId === undefined) {
      focusedFor.current = undefined;
      setFocusMissing(false);
      return;
    }
    if (!rows || focusedFor.current === focusId) return;
    focusedFor.current = focusId;
    const row = rows.find(candidate => candidate.draft.meta.id === focusId);
    const heading = row && document.getElementById(`${row.state === 'kept' ? 'kept-draft' : 'form-draft'}-${focusId}`);
    setFocusMissing(!heading);
    if (!heading) return;
    heading.scrollIntoView?.({block: 'center'});
    heading.focus();
  }, [rows, focusId]);

  const intro = runtime?.contribution.store === 'host' ? t('drafts.page.intro_device') : t('drafts.page.intro_browser');
  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{t('drafts.page.breadcrumb')}</p><h1 ref={headingRef} tabIndex={-1}>{t('drafts.page.title')}</h1><p>{intro}</p></div></header>;
  if (!runtime) return <div className="content-canvas">{header}<Alert variant="info" title={t('drafts.page.not_kept_title')}>{t('drafts.page.not_kept')}</Alert></div>;
  if (runtime.status === 'unavailable') return <div className="content-canvas">{header}<Alert variant="warning" title={t('drafts.page.unavailable_title')}>{t('drafts.page.unavailable')}</Alert></div>;
  if (failed) return <div className="content-canvas">{header}<Alert variant="danger" title={t('drafts.page.failed')} /><Button type="button" variant="secondary" onClick={() => { setFailed(false); setRefresh(value => value + 1); }}>{t('common.try_again')}</Button></div>;
  if (!rows) return <div className="content-canvas">{header}<Skeleton label={t('drafts.page.loading')} lines={3} /></div>;

  /** Discards one draft; one the device refuses, such as while its lease is locked, stays with an error. */
  const discard = async (draft: StoredDraft): Promise<boolean> => {
    try {
      await runtime.store.delete(draft.meta.id);
    } catch {
      setDiscardFailed(draft.meta.id);
      setAnnouncement(t('drafts.page.discard_failed'));
      return false;
    }
    setDiscardFailed(null);
    setAnnouncement(t('drafts.page.discarded'));
    setRows(current => current?.filter(row => row.draft.meta.id !== draft.meta.id) ?? null);
    return true;
  };
  const discardAll = async () => {
    await runtime.store.clear().catch(() => undefined);
    setConfirmAll(false);
    setAnnouncement(t('drafts.page.all_discarded'));
    setRows([]);
  };
  const expiryDays = runtime.contribution.expiryDays;
  const stateLabel = (state: DraftAvailability) => ({
    available: t('drafts.page.state_available'),
    conflicts: t('drafts.page.state_conflicts'),
    unavailable: t('drafts.page.state_unavailable'),
    checking: t('drafts.page.state_checking'),
    kept: t('drafts.page.state_kept'),
  })[state];
  const kindText = (draft: StoredDraft) => {
    if (draft.document.action) return t('drafts.page.kind_action', {action: draft.document.action.label});
    const kind = draft.document.key.kind;
    return kind === 'edit' ? t('drafts.page.kind_edit') : kind === 'action' ? t('drafts.page.kind_action_plain') : t('drafts.page.kind_new');
  };
  const kept = rows.filter(row => row.state === 'kept');
  const forms = rows.filter(row => row.state !== 'kept');
  const noticeText = [
    notices.expired > 0 ? t('drafts.page.notice_expired', {count: notices.expired}) : null,
    notices.dropped > 0 ? t('drafts.page.notice_dropped', {count: notices.dropped}) : null,
    (notices.kept ?? 0) > 0 ? t('drafts.page.notice_kept', {count: notices.kept ?? 0}) : null,
    (notices.returned ?? 0) > 0 ? t('drafts.page.notice_returned', {count: notices.returned ?? 0}) : null,
    (notices.unrestored ?? 0) > 0 ? t('drafts.page.notice_unrestored', {count: notices.unrestored ?? 0}) : null,
    (notices.changes ?? 0) > 0 ? t('drafts.page.notice_changes') : null,
  ].filter((line): line is string => line !== null);
  return <div className="content-canvas">
    {header}
    <div className="sr-only" aria-live="polite">{announcement}</div>
    {noticeText.map(line => <Alert key={line} variant="info" title={line} />)}
    {focusMissing && <Alert variant="info" title={t('drafts.page.focus_missing')} />}
    {discardFailed !== null && forms.some(row => row.draft.meta.id === discardFailed) && <Alert variant="danger" title={t('drafts.page.discard_failed')} />}
    {rows.length === 0
      ? <EmptyState title={t('drafts.page.empty_title')} description={t('drafts.page.empty')} />
      : <>
        {kept.map(({draft, objectLabel}) => <KeptDraft key={draft.meta.id} draft={draft} objectLabel={objectLabel} expiryDays={expiryDays} failed={discardFailed === draft.meta.id} names={referenceNames.get(draft.meta.id)} onDiscard={() => discard(draft)} onCopied={copied => setAnnouncement(copied ? t('drafts.kept.copied') : t('drafts.kept.copy_failed'))} onNavigate={onNavigate} />)}
        {forms.length > 0 && <div className="drafts-table-wrap">
          <table className="drafts-table">
            <caption className="sr-only">{t('drafts.page.caption')}</caption>
            <thead><tr><th scope="col">{t('drafts.page.col_draft')}</th><th scope="col">{t('drafts.page.col_object')}</th><th scope="col">{t('drafts.page.col_kind')}</th><th scope="col">{t('drafts.page.col_changed')}</th><th scope="col">{t('drafts.page.col_expires')}</th><th scope="col">{t('drafts.page.col_state')}</th><th scope="col"><span className="sr-only">{t('common.actions')}</span></th></tr></thead>
            <tbody>{forms.map(({draft, state, objectLabel}) => {
              // A draft whose object or record is not available shows no title.
              const title = state === 'unavailable' ? t('drafts.page.state_unavailable') : draftTitle(draft.document);
              return <tr key={draft.meta.id}>
                <th scope="row" id={`form-draft-${draft.meta.id}`} tabIndex={-1}>{title}</th>
                <td>{objectLabel}</td>
                <td>{kindText(draft)}</td>
                <td>{formatDraftTime(draft.meta.changedAt)}</td>
                <td>{expiresSoon(draft.meta.changedAt, expiryDays) ? t('drafts.page.expires_tomorrow') : formatDraftTime(expiresAt(draft.meta.changedAt, expiryDays))}</td>
                <td>{stateLabel(state)}</td>
                <td><div className="draft-actions">
                  {state !== 'unavailable' && <Button type="button" size="small" variant="secondary" aria-label={t.accessibleName('drafts.page.open_named', {title})} onClick={() => onNavigate(draftRoute(draft))}>{t('common.open')}</Button>}
                  <Button type="button" size="small" variant="quiet" aria-label={t.accessibleName('drafts.page.discard_named', {title})} onClick={() => void discard(draft)}>{t('drafts.page.discard')}</Button>
                </div></td>
              </tr>;
            })}</tbody>
          </table>
        </div>}
        {confirmAll
          ? <div className="object-confirm" role="alertdialog" aria-labelledby="drafts-discard-all"><p id="drafts-discard-all"><strong>{t('drafts.page.discard_all_confirm', {count: rows.length})}</strong> {t('drafts.page.cannot_undo')}</p><div className="draft-actions"><Button type="button" variant="danger" autoFocus onClick={() => void discardAll()}>{t('drafts.page.discard_all')}</Button><Button type="button" variant="secondary" onClick={() => setConfirmAll(false)}>{t('common.cancel')}</Button></div></div>
          : <Button type="button" variant="secondary" onClick={() => setConfirmAll(true)}>{t('drafts.page.discard_all')}</Button>}
      </>}
  </div>;
}
