import {useEffect, useMemo, useRef, useState, type RefObject} from 'react';
import {Alert, Button, EmptyState, Skeleton} from '../components/ui';
import {quote, useT} from '../i18n';
import {formatValue, type ObjectDescription, type ObjectField, type ObjectsClient} from '../objects/api';
import {draftsRoute} from '../drafts/DraftsPage';
import type {AvailableConflict, ConflictField, ConflictIssue, ConflictSide, HeldConflict, SettleChoice, SettleResult, UnavailableConflict} from './api';
import {conflictsRoute, useConflicts} from './context';
import './conflicts.css';

type Navigate = (route: string) => void;
type T = ReturnType<typeof useT>;

/** A value as plain text: rendered by React as a text node, never as markup. */
export function conflictValueText(t: T, field: ConflictField, definition: ObjectField | undefined, value: unknown, names: Record<string, string>): string {
  if (value === null || value === undefined || value === '' || (Array.isArray(value) && value.length === 0)) return t('conflicts.value.empty');
  if (field.field === 'owner') return typeof value === 'string' ? names[value] ?? t('conflicts.value.member') : t('conflicts.value.member');
  if (typeof value === 'boolean') return value ? t('conflicts.value.yes') : t('conflicts.value.no');
  if (definition) {
    const text = formatValue(definition, value, names);
    if (text && text !== '[object Object]') return text;
  }
  if (typeof value === 'string' || typeof value === 'number') return String(value);
  return t('conflicts.value.unshown');
}

function fieldLabel(t: T, field: ConflictField, conflict: AvailableConflict, definition: ObjectField | undefined): string {
  if (definition) return definition.label;
  if (field.label) return field.label;
  if (field.field === 'name') return conflict.nameLabel || t('conflicts.field.name');
  if (field.field === 'owner') return t('conflicts.field.owner');
  return t('conflicts.field.notes');
}

/** Whether the member may see a field: one the object describes to them and they may read, or the record's own name, notes and owner. */
function visible(field: ConflictField, description: ObjectDescription | undefined): ObjectField | 'system' | undefined {
  if (field.field === 'name' || field.field === 'owner' || field.field === 'notes') return 'system';
  const definition = description?.fields.find(candidate => candidate.apiName === field.field);
  if (!definition || definition.access?.read === false) return undefined;
  return definition;
}

function formatTime(t: T, value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? '' : t.intl.formatDate(date, {dateStyle: 'medium', timeStyle: 'short'});
}

type Descriptions = Record<string, ObjectDescription | 'failed'>;

/** What identifies a held conflict as the member reviews it: held again with other values, it is a new review and earlier choices go. */
export function conflictRevision(conflict: HeldConflict): string {
  if (!conflict.available) return `${conflict.object}/${conflict.recordId}/${conflict.heldAt}/unavailable`;
  return `${conflict.object}/${conflict.recordId}/${conflict.officeUpdatedAt}/${conflict.deletion ?? ''}/${JSON.stringify(conflict.fields.map(field => [field.field, field.editable, field.start, field.office, field.mine]))}`;
}

/** The element id of a conflict's card. A record that left and came back can have two cards, held at different times, so the time is part of it. */
export function conflictElementId(conflict: HeldConflict): string {
  return `conflict-${conflict.recordId}-${conflict.heldAt.replace(/[^A-Za-z0-9]/g, '')}`;
}

/** The review of sync conflicts (ADR 0036 slice 2, ADR 0041 §8): each record field by field, with where it started, the office's value and the member's. */
export function ConflictsPage({client, onNavigate, headingRef}: {client: ObjectsClient; onNavigate: Navigate; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const runtime = useConflicts();
  const [descriptions, setDescriptions] = useState<Descriptions>({});
  const [announcement, setAnnouncement] = useState('');
  const ownHeading = useRef<HTMLHeadingElement>(null);
  const heading = headingRef ?? ownHeading;
  // The objects to describe, as a stable key: a poll that finds the same objects describes nothing again.
  const objectsKey = runtime?.state.status === 'ready' ? [...new Set(runtime.state.list.conflicts.filter(item => item.available).map(item => item.object))].sort().join('\n') : '';
  const [attempt, setAttempt] = useState(0);

  // Each object is described once, as the member may see it: fields they may not read are not in it.
  const requested = useRef(new Set<string>());
  useEffect(() => { requested.current.clear(); setDescriptions({}); }, [client]);
  useEffect(() => {
    let live = true;
    for (const object of objectsKey ? objectsKey.split('\n') : []) {
      if (requested.current.has(object)) continue;
      requested.current.add(object);
      client.describe(object)
        .then(description => { if (live) setDescriptions(known => ({...known, [object]: description})); })
        .catch(() => { requested.current.delete(object); if (live) setDescriptions(known => ({...known, [object]: 'failed'})); });
    }
    return () => { live = false; };
  }, [client, objectsKey, attempt]);
  const retryDescribe = (object: string) => {
    setDescriptions(known => Object.fromEntries(Object.entries(known).filter(([name]) => name !== object)));
    setAttempt(value => value + 1);
  };

  const done = (message: string) => {
    setAnnouncement(message);
    runtime?.refresh();
    // The settled card goes: the page's heading takes the focus, so the member carries on from the top of what is left.
    requestAnimationFrame(() => heading.current?.focus());
  };

  const header = <header className="page-header">
    <div>
      <p className="page-header__breadcrumb">{t('conflicts.breadcrumb')}</p>
      <h1 ref={heading} tabIndex={-1}>{t('conflicts.title')}</h1>
      <p>{t('conflicts.intro')}</p>
    </div>
  </header>;

  if (!runtime) return <div className="content-canvas conflicts-page">{header}<Alert variant="info" title={t('conflicts.unoffered.title')}>{t('conflicts.unoffered.body')}</Alert></div>;
  const {state} = runtime;
  return <div className="content-canvas conflicts-page">
    {header}
    <div className="sr-only" role="status" aria-live="polite">{announcement}</div>
    {state.status === 'loading' && <Skeleton label={t('conflicts.loading')} />}
    {state.status === 'error' && state.kind === 'denied' && <Alert variant="warning" title={t('conflicts.denied.title')}>{t('conflicts.denied.body')}</Alert>}
    {state.status === 'error' && state.kind === 'locked' && <Alert variant="warning" title={t('conflicts.locked.title')}>{t('conflicts.locked.body')}</Alert>}
    {state.status === 'error' && state.kind === 'failed' && <Alert variant="danger" title={t('conflicts.failed.title')}>
      <p>{t('conflicts.failed.body')}</p>
      <Button variant="secondary" onClick={runtime.refresh}>{t('common.try_again')}</Button>
    </Alert>}
    {state.status === 'ready' && state.list.conflicts.length === 0 && <EmptyState title={t('conflicts.empty.title')} description={t('conflicts.empty.body')} action={<Button variant="secondary" onClick={() => onNavigate('/')}>{t('conflicts.empty.home')}</Button>} />}
    {state.status === 'ready' && state.list.conflicts.length > 0 && <ol className="conflicts-list">
      {state.list.conflicts.map(conflict => <li key={conflictRevision(conflict)}>
        <ConflictCard conflict={conflict} description={descriptions[conflict.object]} names={state.list.names} onDone={done} onNavigate={onNavigate} onRetryDescribe={() => retryDescribe(conflict.object)} />
      </li>)}
    </ol>}
  </div>;
}

function ConflictCard({conflict, description, names, onDone, onNavigate, onRetryDescribe}: {conflict: HeldConflict; description: ObjectDescription | 'failed' | undefined; names: Record<string, string>; onDone: (message: string) => void; onNavigate: Navigate; onRetryDescribe: () => void}) {
  if (!conflict.available) return <UnavailableCard conflict={conflict} onDone={onDone} onNavigate={onNavigate} />;
  if (description === 'failed') return <DescribeFailedCard conflict={conflict} onRetry={onRetryDescribe} />;
  if (!description) return <ReviewSkeleton />;
  return <ReviewCard conflict={conflict} description={description} names={names} onDone={onDone} />;
}

/** The record's definitions could not be read just now: the record may well still be there, so nothing is said of it being gone. */
function DescribeFailedCard({conflict, onRetry}: {conflict: AvailableConflict; onRetry: () => void}) {
  const t = useT();
  const id = conflictElementId(conflict);
  return <section className="conflict-card" aria-labelledby={id}>
    <p className="conflict-card__object">{conflict.objectLabel}</p>
    <h2 id={id} dir="auto">{conflict.name || t('conflicts.untitled')}</h2>
    <Alert variant="danger" title={t('conflicts.describe_failed.title')}>
      <Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button>
    </Alert>
  </section>;
}

function ReviewSkeleton() {
  const t = useT();
  return <section className="conflict-card"><Skeleton label={t('conflicts.loading')} lines={4} /></section>;
}

/**
 * A record the member may no longer see: nothing of it, not even its name. Their changes to it were not sent; when the host
 * kept them as a draft it says so and links to it, and only then. Removing it asks first, and leaves a kept draft as it is.
 */
function UnavailableCard({conflict, onDone, onNavigate}: {conflict: UnavailableConflict; onDone: (message: string) => void; onNavigate: Navigate}) {
  const t = useT();
  const runtime = useConflicts();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const confirmRef = useRef<HTMLParagraphElement>(null);
  const id = conflictElementId(conflict);
  const dismiss = async () => {
    if (!runtime) return;
    setBusy(true);
    setFailed(false);
    try {
      await runtime.client.dismiss(conflict.object, conflict.recordId);
      onDone(t('conflicts.dismissed'));
    } catch {
      setFailed(true);
      setBusy(false);
    }
  };
  const ask = () => {
    setConfirming(true);
    requestAnimationFrame(() => confirmRef.current?.focus());
  };
  return <section className="conflict-card conflict-card--unavailable" aria-labelledby={id}>
    <h2 id={id}>{t('conflicts.unavailable.title')}</h2>
    <p>{conflict.keptDraft ? t('conflicts.unavailable.body_kept') : t('conflicts.unavailable.body')}</p>
    {conflict.keptDraft && <p><a className="conflict-card__kept-link" href={`${draftsRoute}?draft=${conflict.keptDraft}`} onClick={event => { event.preventDefault(); onNavigate(`${draftsRoute}?draft=${conflict.keptDraft}`); }}>{t('conflicts.unavailable.open_kept')}</a></p>}
    {failed && <Alert variant="danger" title={t('conflicts.settle_failed')} />}
    {confirming
      ? <div className="conflict-card__confirm">
        <p ref={confirmRef} tabIndex={-1} id={`${id}-confirm`}>{conflict.keptDraft ? t('conflicts.unavailable.confirm_kept') : t('conflicts.unavailable.confirm')}</p>
        <div className="conflict-card__actions">
          <Button variant="danger" disabled={busy} aria-busy={busy || undefined} aria-describedby={`${id}-confirm`} onClick={() => void dismiss()}>{t('conflicts.unavailable.confirm_remove')}</Button>
          <Button variant="secondary" disabled={busy} onClick={() => setConfirming(false)}>{t('conflicts.cancel')}</Button>
        </div>
      </div>
      : <div className="conflict-card__actions"><Button variant="secondary" onClick={ask}>{t('conflicts.unavailable.dismiss')}</Button></div>}
  </section>;
}

/** A label for a field the host named: the member's own label for it, never the API name of a field they may not see. */
function namedField(t: T, field: string, conflict: AvailableConflict, description: ObjectDescription, label?: string | null): string {
  if (field === 'deleted') return t('conflicts.dropped.deleted');
  if (field === 'name') return conflict.nameLabel || t('conflicts.field.name');
  if (field === 'owner') return t('conflicts.field.owner');
  if (field === 'notes') return t('conflicts.field.notes');
  const definition = description.fields.find(candidate => candidate.apiName === field && candidate.access?.read !== false);
  return definition?.label ?? label ?? t('conflicts.field.other');
}

function issueText(t: T, issue: ConflictIssue, conflict: AvailableConflict, description: ObjectDescription): string {
  const label = namedField(t, issue.field, conflict, description);
  return issue.detail ? t('conflicts.rejected.issue', {field: label, detail: issue.detail}) : label;
}

function settledMessage(t: T, conflict: AvailableConflict, description: ObjectDescription, result: SettleResult): string {
  const parts = [t('conflicts.settled', {name: conflict.name || t('conflicts.untitled')})];
  if (result.dropped.length > 0) parts.push(t('conflicts.dropped', {fields: t.intl.formatList(result.dropped.map(change => namedField(t, change.field, conflict, description, change.label)), {type: 'conjunction'})}));
  if (result.hidden > 0) parts.push(t('conflicts.hidden'));
  return parts.join(' ');
}

function ReviewCard({conflict, description, names, onDone}: {conflict: AvailableConflict; description: ObjectDescription; names: Record<string, string>; onDone: (message: string) => void}) {
  const t = useT();
  const runtime = useConflicts();
  const [chosen, setChosen] = useState<Record<string, ConflictSide>>({});
  const [keepDeletion, setKeepDeletion] = useState<boolean | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [issues, setIssues] = useState<ConflictIssue[]>([]);
  const errorRef = useRef<HTMLDivElement>(null);
  const shown = conflict.fields.flatMap(field => {
    const found = visible(field, description);
    return found ? [{field, definition: found === 'system' ? undefined : found}] : [];
  });
  const choosable = shown.filter(({field}) => field.editable);
  const deletionOpen = conflict.deletion !== null && keepDeletion === undefined;
  const missing = choosable.filter(({field}) => !chosen[field.field]).length + (deletionOpen ? 1 : 0);
  const deletionReasonId = `${conflictElementId(conflict)}-deletion-reason`;
  const id = conflictElementId(conflict);
  const reasonId = `${id}-reason`;
  const savedBy = conflict.officeUpdatedBy ? names[conflict.officeUpdatedBy] : undefined;
  const time = formatTime(t, conflict.officeUpdatedAt);

  const settle = async (choice: SettleChoice) => {
    if (!runtime) return;
    setBusy(true);
    setError('');
    setIssues([]);
    try {
      const result = await runtime.client.settle(conflict.object, conflict.recordId, choice);
      setBusy(false);
      onDone(settledMessage(t, conflict, description, result));
    } catch (reason) {
      const kind = typeof reason === 'object' && reason !== null && 'kind' in reason ? (reason as {kind: unknown}).kind : undefined;
      if (kind === 'rejected') {
        // The record's rules refused these values: what to fix, by field, and no "try again", since trying again changes nothing.
        setError(t('conflicts.rejected.title'));
        setIssues((reason as {issues?: ConflictIssue[]}).issues ?? []);
      } else {
        setError(kind === 'denied' ? t('conflicts.record_denied') : kind === 'locked' ? t('conflicts.locked.body') : kind === 'unavailable' || kind === 'gone' ? t('conflicts.settle_stale') : t('conflicts.settle_failed'));
      }
      setBusy(false);
      requestAnimationFrame(() => errorRef.current?.focus());
    }
  };
  const perField = () => {
    // Only the fields the member may still change take a side; the host keeps the office's value for the rest.
    const fields = Object.fromEntries(shown.map(({field}) => [field.field, field.editable ? chosen[field.field] ?? 'office' : 'office'])) as Record<string, ConflictSide>;
    void settle({choice: 'fields', fields, ...(conflict.deletion ? {keepDeletion} : {})});
  };

  return <section className="conflict-card" aria-labelledby={id}>
    <p className="conflict-card__object">{conflict.objectLabel}</p>
    <h2 id={id} dir="auto">{conflict.name || t('conflicts.untitled')}</h2>
    <p className="conflict-card__meta">{savedBy ? t.rich('conflicts.office_saved_by', {name: quote(savedBy), time}) : t('conflicts.office_saved', {time})}</p>
    {error && <div ref={errorRef} tabIndex={-1}><Alert variant="danger" title={error}>
      {issues.length > 0 && <>
        <p>{t('conflicts.rejected.body')}</p>
        <ul className="conflict-card__issues">{issues.map((issue, index) => <li key={`${issue.field}-${index}`} dir="auto">{issueText(t, issue, conflict, description)}</li>)}</ul>
      </>}
    </Alert></div>}
    {conflict.hidden > 0 && <p className="conflict-card__hidden">{t('conflicts.hidden')}</p>}
    {conflict.deletion && <fieldset className="conflict-field">
      <legend>{conflict.deletion === 'deleted_on_server' ? t('conflicts.deletion.office') : t('conflicts.deletion.mine')}</legend>
      <div className="conflict-choice">
        <label className="conflict-option"><input type="radio" name={`${id}-deletion`} checked={keepDeletion === true} onChange={() => setKeepDeletion(true)} disabled={busy} /><span>{conflict.deletion === 'deleted_on_server' ? t('conflicts.deletion.keep_deleted') : t('conflicts.deletion.delete')}</span></label>
        <label className="conflict-option"><input type="radio" name={`${id}-deletion`} checked={keepDeletion === false} onChange={() => setKeepDeletion(false)} disabled={busy} /><span>{conflict.deletion === 'deleted_on_server' ? t('conflicts.deletion.restore') : t('conflicts.deletion.keep')}</span></label>
      </div>
    </fieldset>}
    {shown.map(({field, definition}) => {
      const label = fieldLabel(t, field, conflict, definition);
      const name = `${id}-${field.field}`;
      return <fieldset key={field.field} className="conflict-field">
        <legend dir="auto">{label}</legend>
        <dl className="conflict-values">
          <div className="conflict-value conflict-value--start"><dt>{t('conflicts.value.start')}</dt><dd dir="auto">{conflictValueText(t, field, definition, field.start, names)}</dd></div>
          <div className="conflict-value conflict-value--office"><dt>{t('conflicts.value.office')}</dt><dd dir="auto">{conflictValueText(t, field, definition, field.office, names)}</dd></div>
          <div className="conflict-value conflict-value--mine"><dt>{t('conflicts.value.mine')}</dt><dd dir="auto">{conflictValueText(t, field, definition, field.mine, names)}</dd></div>
        </dl>
        {field.editable
          ? <div className="conflict-choice">
            <label className="conflict-option"><input type="radio" name={name} value="mine" checked={chosen[field.field] === 'mine'} onChange={() => setChosen(known => ({...known, [field.field]: 'mine'}))} disabled={busy} /><span>{t('conflicts.choose.mine')}</span></label>
            <label className="conflict-option"><input type="radio" name={name} value="office" checked={chosen[field.field] === 'office'} onChange={() => setChosen(known => ({...known, [field.field]: 'office'}))} disabled={busy} /><span>{t('conflicts.choose.office')}</span></label>
          </div>
          : <p className="conflict-field__locked">{t('conflicts.not_editable')}</p>}
      </fieldset>;
    })}
    {missing > 0 && <p id={reasonId} className="conflict-card__reason">{t('conflicts.choose_remaining', {count: missing})}</p>}
    {deletionOpen && <p id={deletionReasonId} className="conflict-card__reason">{t('conflicts.deletion_first')}</p>}
    <div className="conflict-card__actions">
      <Button variant="primary" disabled={busy || missing > 0} aria-describedby={missing > 0 ? reasonId : undefined} aria-busy={busy || undefined} onClick={perField}>{t('conflicts.apply')}</Button>
      {/* With a deletion to answer, the bulk choices carry that answer, so they wait for it. */}
      <Button variant="secondary" disabled={busy || deletionOpen} aria-describedby={deletionOpen ? deletionReasonId : undefined} onClick={() => void settle({choice: 'mine', ...(conflict.deletion ? {keepDeletion} : {})})}>{t('conflicts.keep_all_mine')}</Button>
      <Button variant="secondary" disabled={busy || deletionOpen} aria-describedby={deletionOpen ? deletionReasonId : undefined} onClick={() => void settle({choice: 'office', ...(conflict.deletion ? {keepDeletion} : {})})}>{t('conflicts.use_all_office')}</Button>
    </div>
  </section>;
}

/** On Today: how many records wait for the member's review, with the way to them. */
export function ConflictsNotice({onNavigate}: {onNavigate: Navigate}) {
  const t = useT();
  const runtime = useConflicts();
  if (runtime?.state.status !== 'ready' || runtime.state.list.conflicts.length === 0) return null;
  const count = runtime.state.list.conflicts.length;
  return <div className="conflicts-notice">
    <Alert variant="warning" title={t('conflicts.notice.title', {count})}>
      <p>{t('conflicts.notice.body')}</p>
      <Button variant="primary" onClick={() => onNavigate(conflictsRoute)}>{t('conflicts.notice.review')}</Button>
    </Alert>
  </div>;
}

/** On a record page: whether this record waits for the member's review. */
export function RecordConflictNotice({apiName, recordId, onNavigate}: {apiName: string; recordId: string; onNavigate: Navigate}) {
  const t = useT();
  const runtime = useConflicts();
  if (runtime?.state.status !== 'ready') return null;
  if (!runtime.state.list.conflicts.some(item => item.available && item.object === apiName && item.recordId === recordId)) return null;
  return <div className="conflicts-notice">
    <Alert variant="warning" title={t('conflicts.record.title')}>
      <p>{t('conflicts.record.body')}</p>
      <Button variant="primary" onClick={() => onNavigate(conflictsRoute)}>{t('conflicts.notice.review')}</Button>
    </Alert>
  </div>;
}
