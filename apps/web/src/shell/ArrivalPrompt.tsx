import {useContext, useEffect, useRef, useState} from 'react';
import {Alert, Button, Modal} from '../components/ui';
import {arrivalChangedEvent, arrivalStartedEvent, type ArrivalPrompt, type ArrivalRecord, type ArrivalState} from '../device/arrival';
import {ArrivalContext} from '../device/arrivalContext';
import {useLanguage, useT} from '../i18n';
import {ObjectsApiError} from '../objects/api';

/** Runs a record's quick action: the objects client's own. */
export type RunArrivalAction = (object: string, id: string, action: string, version: number, values: Record<string, unknown>) => Promise<unknown>;

const wait = (ms: number, signal: AbortSignal) => new Promise<void>(resolve => {
  const timer = window.setTimeout(resolve, ms);
  signal.addEventListener('abort', () => { window.clearTimeout(timer); resolve(); }, {once: true});
});

type Outcome = {kind: 'saved'; name: string} | {kind: 'failed'; message: string} | {kind: 'nothing'};

/**
 * The arrival prompt in the app (ADR 0041 §13). While the member's
 * setting is on, the page waits for the phone's questions and puts each
 * to the member: the plugin's own words, the records due at the place,
 * and two answers of equal weight, neither chosen in advance and neither
 * taken after a while. Saying yes runs the record's ordinary quick
 * action; closing, declining or doing nothing changes nothing. A yes
 * given on the lock screen for one record runs it and says so; a question
 * whose record has since been done, cancelled or moved says there is
 * nothing to start.
 */
export function ArrivalPromptWatcher({run, retryAfterMs = 5000}: {run: RunArrivalAction; retryAfterMs?: number}) {
  const t = useT();
  const client = useContext(ArrivalContext);
  const {language} = useLanguage();
  const [prompt, setPrompt] = useState<ArrivalPrompt | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const showing = useRef(false);
  const runRef = useRef(run);
  runRef.current = run;
  const tRef = useRef(t);
  tRef.current = t;

  const start = async (record: ArrivalRecord) => {
    const say = tRef.current;
    setBusy(record.id);
    try {
      await runRef.current(record.object, record.id, record.action, record.version, {});
      setOutcome({kind: 'saved', name: record.name});
      window.dispatchEvent(new Event(arrivalStartedEvent));
    } catch (error) {
      const message = !(error instanceof ObjectsApiError) ? say('today.next.failed')
        : error.reason === 'conflict' ? say(error.code === 'quick_actions.not_offered' ? 'arrival.prompt.not_offered' : 'arrival.prompt.changed')
          : error.reason === 'denied' ? say('today.next.denied')
            : error.reason === 'missing' ? say('today.next.missing')
              : say('today.next.failed');
      setOutcome({kind: 'failed', message});
    } finally {
      setBusy(null);
    }
  };
  const startRef = useRef(start);
  startRef.current = start;

  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    const {signal} = controller;
    let changed = false;
    const onChange = () => { changed = true; };
    window.addEventListener(arrivalChangedEvent, onChange);
    void (async () => {
      while (!signal.aborted) {
        changed = false;
        let state: ArrivalState;
        try {
          state = await client.state(signal);
        } catch {
          // The shell did not answer: asked again, not given up on.
          await wait(retryAfterMs, signal);
          continue;
        }
        if (signal.aborted || !state.available) return;
        if (!state.enabled) {
          // Off: looked at again when the member changes it, or in a while.
          for (let waited = 0; waited < 60 && !changed && !signal.aborted; waited += 1) await wait(1000, signal);
          continue;
        }
        // The lock screen's question follows the language the app is in.
        if (state.language !== language) await client.change({language}).catch(() => undefined);
        while (!signal.aborted && !changed) {
          if (showing.current) { await wait(500, signal); continue; }
          try {
            const next = await client.nextPrompt(signal);
            if (!next || signal.aborted) continue;
            showing.current = true;
            setOutcome(null);
            setPrompt(next);
            if (next.accepted && next.records.length === 1) void startRef.current(next.records[0]);
            else if (next.accepted && next.records.length === 0) setOutcome({kind: 'nothing'});
          } catch {
            await wait(retryAfterMs, signal);
            break;
          }
        }
      }
    })();
    return () => { controller.abort(); window.removeEventListener(arrivalChangedEvent, onChange); };
  }, [client, language, retryAfterMs]);

  if (!prompt) return null;
  const close = () => { showing.current = false; setPrompt(null); setOutcome(null); };
  const title = prompt.question || t('arrival.prompt.title');
  if (outcome || (prompt.accepted && prompt.records.length === 1)) {
    return <Modal title={prompt.accept || title} onClose={close} busy={busy !== null}>
      <div className="arrival-prompt" role="status" aria-live="polite">
        {!outcome && <p>{t('arrival.prompt.saving')}</p>}
        {outcome?.kind === 'saved' && <><p className="arrival-prompt__name">{outcome.name}</p><p>{t('arrival.prompt.saved')}</p></>}
        {outcome?.kind === 'nothing' && <p>{t('arrival.prompt.nothing')}</p>}
        {outcome?.kind === 'failed' && <Alert variant="warning" title={t('arrival.prompt.failed_title')}>{outcome.message}</Alert>}
        <div className="arrival-prompt__actions"><Button variant="secondary" disabled={busy !== null} onClick={close}>{t('common.close')}</Button></div>
      </div>
    </Modal>;
  }
  return <Modal title={t('arrival.prompt.title')} onClose={close} busy={busy !== null}>
    <div className="arrival-prompt">
      {/* Focus lands on the question, not on an answer. */}
      <p className="arrival-prompt__question" tabIndex={0}>{title}</p>
      <ul className="arrival-prompt__records">
        {prompt.records.map(record => <li key={`${record.object}:${record.id}`}>
          <span className="arrival-prompt__name">{record.name}</span>
          <Button variant="secondary" loading={busy === record.id} disabled={busy !== null} aria-label={t.accessibleName('arrival.prompt.choose', {action: prompt.accept, name: record.name})} onClick={() => void start(record)}>{prompt.accept}</Button>
        </li>)}
      </ul>
      <div className="arrival-prompt__actions"><Button variant="secondary" disabled={busy !== null} onClick={close}>{prompt.decline}</Button></div>
    </div>
  </Modal>;
}
