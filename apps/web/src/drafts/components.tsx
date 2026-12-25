import {useEffect, useRef, useState, type ReactNode} from 'react';
import {Alert, Button} from '../components/ui';
import {draftAnnouncement, draftStatusText, type DraftState} from './autosave';
import {draftTitle} from './model';
import {expiresSoon, type DraftNotices, type StoredDraft} from './types';
import './drafts.css';
import {activeText, formatLocale, quote, useT} from '../i18n';

export function formatDraftTime(at: number, now = Date.now()): string {
  const date = new Date(at);
  const today = new Date(now);
  const time = {hour: '2-digit', minute: '2-digit'} as const;
  if (date.toDateString() === today.toDateString()) return date.toLocaleTimeString(formatLocale(), time);
  return date.toLocaleString(formatLocale(), {day: 'numeric', month: 'short', ...time});
}

const strong = (chunks: ReactNode[]) => <strong>{chunks}</strong>;

/** "3 drafts expired", "1 draft could not be restored": shown once, then reset (ADR 0036 §8). */
export function noticeLines(notices: DraftNotices): string[] {
  const lines: string[] = [];
  if (notices.expired > 0) lines.push(activeText('drafts.page.notice_expired', {count: notices.expired}));
  if (notices.dropped > 0) lines.push(activeText('drafts.page.notice_dropped', {count: notices.dropped}));
  // The member's changes that went with a field (ADR 0036 §5.5): no field, no value, no count.
  if ((notices.changes ?? 0) > 0) lines.push(activeText('drafts.page.notice_changes'));
  return lines;
}

/**
 * The form footer's draft state as text (ADR 0036 §8). The polite live
 * region holds only the state ("Draft saved", a problem), so a screen
 * reader hears the first save and changes of state, never each save while
 * the member types; the time beside it is for sighted members.
 */
export function DraftStatus({state, unavailable = false, maxDrafts = 50}: {state: DraftState; unavailable?: boolean; maxDrafts?: number}) {
  const current = unavailable ? 'unavailable' as const : state;
  const text = current !== 'unavailable' && current.kind === 'failed' && current.reason === 'limit'
    ? activeText('drafts.status.limit', {max: maxDrafts})
    : draftStatusText(current);
  const announcement = draftAnnouncement(current, maxDrafts);
  const failed = unavailable || (state.kind === 'failed');
  return <div className={failed ? 'draft-status draft-status--problem' : 'draft-status'}>
    <span className="sr-only" role="status" aria-live="polite">{announcement}</span>
    <span aria-hidden="true">{text}</span>
  </div>;
}

/** Offered above the fields when a form opens with a draft; until the member chooses, nothing is overwritten. */
export function RestorePrompt({draft, notices, expiryDays, busy = false, onRestore, onDiscard}: {draft: StoredDraft; notices: DraftNotices; expiryDays: number; busy?: boolean; onRestore: () => void; onDiscard: () => void}) {
  const t = useT();
  const restoreRef = useRef<HTMLButtonElement>(null);
  useEffect(() => { restoreRef.current?.focus(); }, []);
  const soon = expiresSoon(draft.meta.changedAt, expiryDays);
  return <section className="draft-prompt" aria-labelledby={`draft-prompt-${draft.meta.id}`}>
    <p id={`draft-prompt-${draft.meta.id}`}><strong>{t.rich('drafts.prompt.title', {time: quote(formatDraftTime(draft.meta.changedAt))})}</strong>{soon && <> {t('drafts.prompt.expires')}</>}</p>
    {noticeLines(notices).map(line => <p key={line} className="draft-prompt__notice">{line}</p>)}
    <div className="draft-actions">
      <Button type="button" ref={restoreRef} size="small" loading={busy} onClick={onRestore}>{t('drafts.prompt.restore')}</Button>
      <Button type="button" size="small" variant="secondary" disabled={busy} onClick={onDiscard}>{t('drafts.prompt.discard')}</Button>
    </div>
  </section>;
}

/** Cancel or Escape on a form with a saved draft (ADR 0036 §8); keeping is the default, as closing an email draft keeps it. */
export function CancelChoice({onKeep, onDiscard, onBack}: {onKeep: () => void; onDiscard: () => void; onBack: () => void}) {
  const t = useT();
  const keepRef = useRef<HTMLButtonElement>(null);
  useEffect(() => { keepRef.current?.focus(); }, []);
  return <div className="draft-cancel" role="group" aria-labelledby="draft-cancel-title">
    <p id="draft-cancel-title">{t.rich('drafts.cancel.question', {b: strong})}</p>
    <div className="draft-actions">
      <Button type="button" ref={keepRef} size="small" onClick={onKeep}>{t('drafts.cancel.keep')}</Button>
      <Button type="button" size="small" variant="danger" onClick={onDiscard}>{t('drafts.cancel.discard')}</Button>
      <Button type="button" size="small" variant="quiet" onClick={onBack}>{t('drafts.cancel.back')}</Button>
    </div>
  </div>;
}

/** New on an object with unsaved new-record drafts: continue one, or start another (ADR 0036 §8). */
export function CreateDraftChooser({drafts, expiryDays, onContinue, onStartNew}: {drafts: StoredDraft[]; expiryDays: number; onContinue: (draft: StoredDraft) => void; onStartNew: () => void}) {
  const t = useT();
  const headingId = 'draft-chooser-title';
  return <section className="draft-chooser" aria-labelledby={headingId}>
    <p id={headingId}><strong>{t('drafts.chooser.title', {count: drafts.length})}</strong></p>
    <ul>
      {drafts.map(draft => <li key={draft.meta.id}>
        <span>{t.rich(expiresSoon(draft.meta.changedAt, expiryDays) ? 'drafts.chooser.item_expires' : 'drafts.chooser.item', {title: quote(draftTitle(draft.document)), time: quote(formatDraftTime(draft.meta.changedAt))})}</span>
        <Button type="button" size="small" variant="secondary" onClick={() => onContinue(draft)} aria-label={t.accessibleName('drafts.chooser.continue_named', {title: draftTitle(draft.document)})}>{t('drafts.chooser.continue')}</Button>
      </li>)}
    </ul>
    <Button type="button" size="small" onClick={onStartNew}>{t('drafts.chooser.start_new')}</Button>
  </section>;
}

/** The form's draft alerts: restore problems and the fields a restore left out. */
export function DraftMessages({message, dropped}: {message: {tone: 'info' | 'warning'; text: string} | null; dropped: string[]}) {
  const t = useT();
  return <>
    {message && <Alert variant={message.tone} title={message.text} />}
    {dropped.length > 0 && <Alert variant="warning" title={t('drafts.form.restored')}>
      <ul>{dropped.map(line => <li key={line}>{line}</li>)}</ul>
    </Alert>}
  </>;
}

/** A blocked draft (unavailable, or with conflicts in this slice): it can be kept or discarded. */
export function BlockedDraft({onKeep, onDiscard}: {onKeep: () => void; onDiscard: () => void}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  return <div className="draft-actions">
    <Button type="button" size="small" variant="secondary" onClick={onKeep} disabled={busy}>{t('drafts.cancel.keep')}</Button>
    <Button type="button" size="small" variant="danger" loading={busy} onClick={() => { setBusy(true); onDiscard(); }}>{t('drafts.cancel.discard')}</Button>
  </div>;
}
