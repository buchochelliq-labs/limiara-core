/** What is asked before a field is deleted, and said after (ADR 0055 §5). */
import {useEffect, useRef, useState, type ReactNode} from 'react';
import {quote, useT, type MessageId} from '../i18n';
import {ObjectsApiError, RECYCLE_BIN_RETENTION_DAYS, type FieldDeletionPreview, type ObjectField, type ObjectsClient} from './api';
import {Question} from './Question';

/** How long the question waits to be told what goes with the field: without it, it says that it could not be checked. */
const PREVIEW_MS = 5_000;
/** How long a deletion may go without an answer. */
const DELETE_MS = 30_000;

type Asked = {
  field: ObjectField;
  /** What goes with it; null when nobody could say. */
  preview: FieldDeletionPreview | null;
  opener: Element | null;
};

/** Does the work, which fails and is stopped when it takes too long, whether or not it heeds its signal. */
async function within<Value>(ms: number, controller: AbortController, work: (signal: AbortSignal) => Promise<Value>): Promise<Value> {
  let late: ReturnType<typeof setTimeout> | undefined;
  const over = new Promise<never>((_, reject) => { late = setTimeout(() => { reject(new Error('no answer in time')); controller.abort(); }, ms); });
  try {
    return await Promise.race([work(controller.signal), over]);
  } finally {
    clearTimeout(late);
  }
}

function FieldDeleteQuestion({asked: {field, preview, opener}, onConfirm, onCancel}: {asked: Asked; onConfirm: () => void; onCancel: () => void}) {
  const t = useT();
  const days = RECYCLE_BIN_RETENTION_DAYS;
  return <Question title={t.rich('objects.manager.delete_field.ask', {name: quote(field.label)})} confirm={t('objects.manager.delete_field.confirm')} opener={opener} onConfirm={onConfirm} onCancel={onCancel}>
    {preview === null && <p>{t('objects.manager.delete_field.unknown', {days})}</p>}
    {preview !== null && preview.files > 0 && <p>{t('objects.manager.delete_field.files', {count: preview.files, days})}</p>}
    {preview !== null && preview.quickActions > 0 && <p>{t('objects.manager.delete_field.actions', {count: preview.quickActions})}</p>}
    <p>{t('objects.manager.delete_field.values')} {t('objects.manager.delete_field.undo')}</p>
  </Question>;
}

/** Why a field was not deleted, or may have been, and whether what the page shows of it may be out of date. */
function refusal(reason: unknown): {id: MessageId; stale: boolean} {
  // An answer that was cut off, or never came: the server may have deleted it.
  if (!(reason instanceof ObjectsApiError)) return {id: 'objects.manager.delete_field.no_answer', stale: true};
  if (reason.code === 'records.version_conflict') return {id: 'objects.manager.delete_field.changed', stale: true};
  if (reason.reason === 'missing') return {id: 'objects.manager.delete_field.gone', stale: true};
  if (reason.code === 'objects.field_in_use') return {id: 'objects.manager.delete_field.in_use', stale: false};
  if (reason.code === 'auth.permission_denied') return {id: 'objects.manager.delete_field.denied', stale: false};
  if (reason.code === 'sync.server_only') return {id: 'objects.manager.delete_field.server_only', stale: false};
  if (reason.reason === 'unavailable') return {id: 'objects.manager.delete_field.no_answer', stale: false};
  return {id: 'objects.manager.delete_field.failed', stale: false};
}

type Run = {field: string; step: 'checking' | 'deleting'};

/**
 * Deletes a field of the object, one at a time, once the member said yes.
 * `fields` are the object's as last loaded, undefined while they load.
 */
export function useFieldDelete({client, apiName, fields, onStart, onDone}: {
  client: ObjectsClient;
  apiName: string;
  fields: readonly ObjectField[] | undefined;
  /** A deletion starts: what the page said of the last one no longer holds. */
  onStart: () => void;
  /** Told what to say, and whether to load the fields again. */
  onDone: (message: string, reload: boolean) => void;
}): {
  run: Run | null;
  ask: (field: ObjectField, opener: Element) => void;
  /** The question, and what is under way for a screen reader. */
  view: ReactNode;
} {
  const t = useT();
  const [run, setRun] = useState<Run | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  // Refs, since two taps can come before the page shows the first.
  const checking = useRef<{field: string; opener: Element; controller: AbortController} | null>(null);
  const deleting = useRef(false);
  const left = useRef(false);
  const latest = useRef(fields);
  useEffect(() => { latest.current = fields; });

  useEffect(() => {
    left.current = false;
    const stop = () => {
      const check = checking.current;
      checking.current = null;
      check?.controller.abort();
      return check !== null;
    };
    // A question that comes late must not open over something else the member started meanwhile.
    const elsewhere = (event: Event) => {
      const target = event.target;
      if (!(target instanceof Element) || checking.current?.opener.contains(target)) return;
      if (event.type === 'click' && !target.closest('a, button, input, select, textarea, label, summary, [role="button"]')) return;
      if (stop()) setRun(null);
    };
    document.addEventListener('click', elsewhere, true);
    document.addEventListener('input', elsewhere, true);
    return () => {
      left.current = true;
      stop();
      document.removeEventListener('click', elsewhere, true);
      document.removeEventListener('input', elsewhere, true);
    };
  }, []);

  const ask = async (field: ObjectField, opener: Element) => {
    if (checking.current || deleting.current) return;
    const mine = {field: field.apiName, opener, controller: new AbortController()};
    checking.current = mine;
    setRun({field: field.apiName, step: 'checking'});
    // It is only told: whatever keeps it from coming, the member may still delete the field, and the server decides.
    const preview = await within(PREVIEW_MS, mine.controller, signal => client.previewFieldDeletion(apiName, field.apiName, signal)).catch(() => null);
    if (checking.current !== mine) return;
    checking.current = null;
    setRun(null);
    // The fields may have loaded again meanwhile, with another version, or without this one.
    const now = latest.current ? latest.current.find(item => item.apiName === field.apiName) : field;
    if (!now) { onDone(t('objects.manager.delete_field.gone', {name: field.label}), false); return; }
    setAsked({field: now, preview, opener: opener.isConnected ? opener : [...document.querySelectorAll('[data-field-delete]')].find(item => item.getAttribute('data-field-delete') === field.apiName) ?? null});
  };
  const remove = async (field: ObjectField) => {
    setAsked(null);
    if (deleting.current) return;
    deleting.current = true;
    onStart();
    setRun({field: field.apiName, step: 'deleting'});
    let id: MessageId = 'objects.manager.delete_field.done';
    let reload = true;
    try {
      await within(DELETE_MS, new AbortController(), signal => client.deleteField(apiName, field.apiName, field.version, signal));
    } catch (reason) {
      ({id, stale: reload} = refusal(reason));
    }
    deleting.current = false;
    if (left.current) return;
    setRun(null);
    onDone(t(id, {name: field.label}), reload);
  };

  return {
    run,
    ask: (field, opener) => void ask(field, opener),
    view: <>
      <div className="sr-only" role="status">{run && t(run.step === 'checking' ? 'objects.manager.delete_field.counting' : 'objects.manager.delete_field.deleting')}</div>
      {asked && <FieldDeleteQuestion asked={asked} onConfirm={() => void remove(asked.field)} onCancel={() => setAsked(null)} />}
    </>,
  };
}
