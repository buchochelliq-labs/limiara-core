/** What is asked before a field is deleted, and said after (ADR 0055 §5). */
import {useEffect, useRef, useState, type ReactNode} from 'react';
import {quote, useT, type MessageId} from '../i18n';
import {ObjectsApiError, RECYCLE_BIN_RETENTION_DAYS, type ObjectField, type ObjectsClient} from './api';
import {Question} from './Question';

/** How long the question waits for the count: without it, it says that there is none. */
const COUNT_MS = 5_000;

type Asked = {
  field: ObjectField;
  /** How many files go with it; null when nobody could say. */
  files: number | null;
  opener: Element | null;
};

/** The count is only told: whatever keeps it from coming, the member may still delete the field, and the server decides. */
async function count(client: ObjectsClient, apiName: string, field: string, controller: AbortController): Promise<number | null> {
  let late: ReturnType<typeof setTimeout> | undefined;
  const none = new Promise<null>(resolve => { late = setTimeout(() => { controller.abort(); resolve(null); }, COUNT_MS); });
  try {
    return await Promise.race([client.filesGoingWith(apiName, field, controller.signal), none]);
  } catch {
    return null;
  } finally {
    clearTimeout(late);
  }
}

function FieldDeleteQuestion({asked: {field, files, opener}, onConfirm, onCancel}: {asked: Asked; onConfirm: () => void; onCancel: () => void}) {
  const t = useT();
  const days = RECYCLE_BIN_RETENTION_DAYS;
  return <Question title={t.rich('objects.manager.delete_field.ask', {name: quote(field.label)})} confirm={t('objects.manager.delete_field.confirm')} opener={opener} onConfirm={onConfirm} onCancel={onCancel}>
    {files === null ? <p>{t('objects.manager.delete_field.files_unknown', {days})}</p> : files > 0 && <p>{t('objects.manager.delete_field.files', {count: files, days})}</p>}
    <p>{t('objects.manager.delete_field.values')} {t('objects.manager.delete_field.undo')}</p>
  </Question>;
}

/** Why a field was not deleted, and whether what the page shows of it is out of date. */
function refusal(reason: unknown): {id: MessageId; stale: boolean} {
  if (!(reason instanceof ObjectsApiError)) return {id: 'objects.manager.delete_field.failed', stale: false};
  if (reason.code === 'records.version_conflict') return {id: 'objects.manager.delete_field.changed', stale: true};
  if (reason.reason === 'missing') return {id: 'objects.manager.delete_field.gone', stale: true};
  if (reason.code === 'objects.field_in_use') return {id: 'objects.manager.delete_field.in_use', stale: false};
  if (reason.code === 'auth.permission_denied') return {id: 'objects.manager.delete_field.denied', stale: false};
  if (reason.reason === 'unavailable') return {id: 'objects.manager.delete_field.no_answer', stale: false};
  return {id: 'objects.manager.delete_field.failed', stale: false};
}

/**
 * Deletes a field of the object, one at a time, once the member said yes.
 * `onDone` is told what to say, and whether to load the fields again.
 */
export function useFieldDelete(client: ObjectsClient, apiName: string, onDone: (message: string, reload: boolean) => void): {
  /** The field being counted or deleted. */
  busy: string | null;
  ask: (field: ObjectField) => void;
  /** The question, and what is under way for a screen reader. */
  view: ReactNode;
} {
  const t = useT();
  const [run, setRun] = useState<{field: string; step: 'counting' | 'deleting'} | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  // Two taps can come before the page shows the first.
  const running = useRef(false);
  const counting = useRef<AbortController | null>(null);
  const left = useRef(false);
  useEffect(() => { left.current = false; return () => { left.current = true; counting.current?.abort(); }; }, []);

  const ask = async (field: ObjectField) => {
    if (running.current) return;
    running.current = true;
    const opener = document.activeElement;
    const controller = new AbortController();
    counting.current = controller;
    setRun({field: field.apiName, step: 'counting'});
    const files = await count(client, apiName, field.apiName, controller);
    running.current = false;
    if (left.current) return;
    setRun(null);
    setAsked({field, files, opener});
  };
  const remove = async (field: ObjectField) => {
    setAsked(null);
    if (running.current) return;
    running.current = true;
    setRun({field: field.apiName, step: 'deleting'});
    let id: MessageId = 'objects.manager.delete_field.done';
    let reload = true;
    try {
      await client.deleteField(apiName, field.apiName, field.version);
    } catch (reason) {
      ({id, stale: reload} = refusal(reason));
    }
    running.current = false;
    if (left.current) return;
    setRun(null);
    onDone(t(id, {name: field.label}), reload);
  };

  return {
    busy: run?.field ?? null,
    ask: field => void ask(field),
    view: <>
      <div className="sr-only" role="status">{run && t(run.step === 'counting' ? 'objects.manager.delete_field.counting' : 'objects.manager.delete_field.deleting')}</div>
      {asked && <FieldDeleteQuestion asked={asked} onConfirm={() => void remove(asked.field)} onCancel={() => setAsked(null)} />}
    </>,
  };
}
