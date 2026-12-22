import {useEffect, useState, type RefObject} from 'react';
import {Alert, Button, EmptyState, Skeleton} from '../components/ui';
import type {ObjectsClient} from '../objects/api';
import {useT} from '../i18n';
import {formatDraftTime} from './components';
import {draftTitle, planRestore} from './model';
import {useDrafts} from './runtime';
import {expiresAt, expiresSoon, type DraftNotices, type StoredDraft} from './types';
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

/** A kept value as plain text: the record API's value, never markup (ADR 0036 §5). */
export function keptText(value: unknown, words?: {yes: string; no: string}): string {
  if (value === null || value === undefined || value === '') return '';
  if (typeof value === 'string') return value;
  if (typeof value === 'boolean') return words ? (value ? words.yes : words.no) : String(value);
  if (typeof value === 'number') return String(value);
  if (Array.isArray(value)) return value.map(item => keptText(item, words)).filter(Boolean).join(', ');
  if (typeof value === 'object') return Object.values(value as Record<string, unknown>).map(item => keptText(item, words)).filter(Boolean).join(', ');
  return '';
}

/** Unsent edits kept when a record left the device (ADR 0041 §8): only what the member typed, to copy and discard. */
function KeptDraft({draft, objectLabel, expiryDays, onDiscard, onCopied}: {draft: StoredDraft; objectLabel: string; expiryDays: number; onDiscard: () => void; onCopied: (copied: boolean) => void}) {
  const t = useT();
  const headingId = `kept-draft-${draft.meta.id}`;
  const values = Object.entries(draft.document.kept?.values ?? {});
  const words = {yes: t('drafts.kept.yes'), no: t('drafts.kept.no')};
  const label = (field: string, kept: {label: string | null}) => kept.label ?? (field === 'name' ? t('drafts.kept.name') : t('drafts.kept.notes'));
  const copy = async () => {
    const text = values.map(([field, kept]) => `${label(field, kept)}: ${keptText(kept.value, words)}`).join('\n');
    try {
      await navigator.clipboard.writeText(text);
      onCopied(true);
    } catch {
      onCopied(false);
    }
  };
  return <section className="kept-draft" aria-labelledby={headingId}>
    <h2 id={headingId}>{t('drafts.kept.title', {object: objectLabel})}</h2>
    <p className="kept-draft__meta">{t('drafts.kept.when', {time: formatDraftTime(draft.meta.changedAt)})} · {expiresSoon(draft.meta.changedAt, expiryDays) ? t('drafts.page.expires_tomorrow') : t('drafts.kept.expires', {time: formatDraftTime(expiresAt(draft.meta.changedAt, expiryDays))})}</p>
    <p>{t('drafts.kept.help')}</p>
    <dl className="kept-draft__values">
      {values.map(([field, kept]) => <div key={field}>
        <dt>{label(field, kept)}</dt>
        <dd>{keptText(kept.value, words) || t('drafts.kept.empty')}</dd>
      </div>)}
    </dl>
    <div className="draft-actions">
      <Button type="button" size="small" variant="secondary" onClick={() => void copy()}>{t('drafts.kept.copy')}</Button>
      <Button type="button" size="small" variant="danger" aria-label={t('drafts.kept.discard_named', {object: objectLabel})} onClick={onDiscard}>{t('drafts.kept.discard')}</Button>
    </div>
  </section>;
}

/** The member's drafts in this workspace, from the user menu (ADR 0036 §8). */
export function DraftsPage({client, onNavigate, headingRef}: {client: ObjectsClient; onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const runtime = useDrafts();
  const [rows, setRows] = useState<Row[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [notices, setNotices] = useState<DraftNotices>({expired: 0, dropped: 0});
  const [confirmAll, setConfirmAll] = useState(false);
  const [announcement, setAnnouncement] = useState('');
  const [refresh, setRefresh] = useState(0);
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
      } catch {
        if (!cancelled) setFailed(true);
      }
    })();
    return () => { cancelled = true; };
  }, [client, runtime, refresh]);

  const intro = runtime?.contribution.store === 'host' ? t('drafts.page.intro_device') : t('drafts.page.intro_browser');
  const header = <header className="page-header"><div><p className="page-header__breadcrumb">{t('drafts.page.breadcrumb')}</p><h1 ref={headingRef} tabIndex={-1}>{t('drafts.page.title')}</h1><p>{intro}</p></div></header>;
  if (!runtime) return <div className="content-canvas">{header}<Alert variant="info" title={t('drafts.page.not_kept_title')}>{t('drafts.page.not_kept')}</Alert></div>;
  if (runtime.status === 'unavailable') return <div className="content-canvas">{header}<Alert variant="warning" title={t('drafts.page.unavailable_title')}>{t('drafts.page.unavailable')}</Alert></div>;
  if (failed) return <div className="content-canvas">{header}<Alert variant="danger" title={t('drafts.page.failed')} /><Button type="button" variant="secondary" onClick={() => { setFailed(false); setRefresh(value => value + 1); }}>{t('common.try_again')}</Button></div>;
  if (!rows) return <div className="content-canvas">{header}<Skeleton label={t('drafts.page.loading')} lines={3} /></div>;

  const discard = async (draft: StoredDraft) => {
    await runtime.store.delete(draft.meta.id).catch(() => undefined);
    setAnnouncement(t('drafts.page.discarded'));
    setRows(current => current?.filter(row => row.draft.meta.id !== draft.meta.id) ?? null);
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
    return kind === 'edit' ? t('drafts.page.kind_edit') : kind === 'action' ? t('drafts.page.kind_action', {action: ''}) : t('drafts.page.kind_new');
  };
  const kept = rows.filter(row => row.state === 'kept');
  const forms = rows.filter(row => row.state !== 'kept');
  const noticeText = [
    notices.expired > 0 ? t('drafts.page.notice_expired', {count: notices.expired}) : null,
    notices.dropped > 0 ? t('drafts.page.notice_dropped', {count: notices.dropped}) : null,
    (notices.kept ?? 0) > 0 ? t('drafts.page.notice_kept', {count: notices.kept ?? 0}) : null,
  ].filter((line): line is string => line !== null);
  return <div className="content-canvas">
    {header}
    <div className="sr-only" aria-live="polite">{announcement}</div>
    {noticeText.map(line => <Alert key={line} variant="info" title={line} />)}
    {rows.length === 0
      ? <EmptyState title={t('drafts.page.empty_title')} description={t('drafts.page.empty')} />
      : <>
        {kept.map(({draft, objectLabel}) => <KeptDraft key={draft.meta.id} draft={draft} objectLabel={objectLabel} expiryDays={expiryDays} onDiscard={() => void discard(draft)} onCopied={copied => setAnnouncement(copied ? t('drafts.kept.copied') : t('drafts.kept.copy_failed'))} />)}
        {forms.length > 0 && <div className="drafts-table-wrap">
          <table className="drafts-table">
            <caption className="sr-only">{t('drafts.page.caption')}</caption>
            <thead><tr><th scope="col">{t('drafts.page.col_draft')}</th><th scope="col">{t('drafts.page.col_object')}</th><th scope="col">{t('drafts.page.col_kind')}</th><th scope="col">{t('drafts.page.col_changed')}</th><th scope="col">{t('drafts.page.col_expires')}</th><th scope="col">{t('drafts.page.col_state')}</th><th scope="col"><span className="sr-only">{t('common.actions')}</span></th></tr></thead>
            <tbody>{forms.map(({draft, state, objectLabel}) => {
              // A draft whose object or record is not available shows no title.
              const title = state === 'unavailable' ? t('drafts.page.state_unavailable') : draftTitle(draft.document);
              return <tr key={draft.meta.id}>
                <th scope="row">{title}</th>
                <td>{objectLabel}</td>
                <td>{kindText(draft)}</td>
                <td>{formatDraftTime(draft.meta.changedAt)}</td>
                <td>{expiresSoon(draft.meta.changedAt, expiryDays) ? t('drafts.page.expires_tomorrow') : formatDraftTime(expiresAt(draft.meta.changedAt, expiryDays))}</td>
                <td>{stateLabel(state)}</td>
                <td><div className="draft-actions">
                  {state !== 'unavailable' && <Button type="button" size="small" variant="secondary" aria-label={t('drafts.page.open_named', {title})} onClick={() => onNavigate(draftRoute(draft))}>{t('common.open')}</Button>}
                  <Button type="button" size="small" variant="quiet" aria-label={t('drafts.page.discard_named', {title})} onClick={() => void discard(draft)}>{t('drafts.page.discard')}</Button>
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
