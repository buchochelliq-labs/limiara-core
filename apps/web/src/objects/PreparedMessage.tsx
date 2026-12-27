import React, {useEffect, useRef, useState} from 'react';
import {ChatText} from '@phosphor-icons/react';
import {useLanguage, useT, type MessageId} from '../i18n';
import {isMessageBody, isMessageNumber, ObjectsApiError, type PreparedMessage} from './api';
import {messageHost} from './messageLink';

// What follows an action that prepares a message (ADR 0041 §9), wherever
// the action is run: My day's next card and the record page share it, so
// the two behave alike. The action is already saved. In the iPhone app the
// engine then writes the text as the member, and the shell is handed its
// number and text and opens Messages; everywhere else the action only
// saves. Nothing is sent, and nothing is recorded as sent.

/** Asks the engine for the message an action prepares for one record. */
export type PrepareMessage = (object: string, record: string, action: string, locale: string) => Promise<PreparedMessage>;

type Asked = {object: string; record: string; action: string};
/** What became of the message the last action prepared. */
export type MessageOutcome =
  | Asked & {state: 'ready' | 'written'; to: string; body: string}
  | Asked & {state: 'no_number' | 'not_here' | 'unprepared' | 'failed' | 'refused'};

/** What is said of each outcome. */
export const messageNotices = {
  ready: 'today.next.message_ready',
  written: 'today.next.message_written',
  no_number: 'today.next.message_none',
  not_here: 'today.next.message_not_here',
  unprepared: 'today.next.message_unprepared',
  failed: 'today.next.message_failed',
  // The shell will not open this number or text: asking again cannot help.
  refused: 'today.next.message_failed',
} as const satisfies Record<MessageOutcome['state'], MessageId>;

export type PreparedMessages = {
  outcome: MessageOutcome | null;
  /** A request to the engine or the shell is out. */
  busy: boolean;
  /** What the last retry or reopening came to, for a live region. */
  said: string;
  clear(): void;
  /** Prepares and opens the message of a saved action; what to announce, or null where nothing is prepared. */
  run(object: string, record: string, action: string): Promise<string | null>;
  /** Asks the shell to open Messages again with the same number and text. */
  reopen(): Promise<void>;
  /** Prepares the message again after it could not be; the action is not run again. */
  retry(): Promise<void>;
};

/** Whether the shell opens a prepared message here, asked while `wanted`; undefined until it says. A no is asked again once the app is back in front. */
export function useMessagesOpen(wanted: boolean): boolean | undefined {
  const [open, setOpen] = useState<boolean>();
  useEffect(() => {
    if (!wanted) { setOpen(undefined); return; }
    let over = false;
    let found = false;
    const read = () => { void messageHost.onPhone().then(here => { if (!over) { found = here; setOpen(here); } }); };
    read();
    const onShown = () => { if (!found && document.visibilityState === 'visible') read(); };
    document.addEventListener('visibilitychange', onShown);
    return () => { over = true; document.removeEventListener('visibilitychange', onShown); };
  }, [wanted]);
  return open;
}

export function usePreparedMessage(prepare: PrepareMessage | undefined): PreparedMessages {
  const t = useT();
  const {language} = useLanguage();
  const [outcome, setOutcome] = useState<MessageOutcome | null>(null);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState('');
  // One request at a time: a second press while one is out does nothing.
  const inFlight = useRef(false);
  const guarded = async <T,>(work: () => Promise<T>, otherwise: T): Promise<T> => {
    if (inFlight.current) return otherwise;
    inFlight.current = true;
    setBusy(true);
    try {
      return await work();
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };
  const write = async (asked: Asked): Promise<string | null> => {
    if (!prepare || !await messageHost.onPhone()) return null;
    let next: MessageOutcome;
    try {
      const prepared = await prepare(asked.object, asked.record, asked.action, language);
      // Only a number and a text reach the shell, whatever the host answered.
      if (prepared.status === 'ready' && !(isMessageNumber(prepared.to) && isMessageBody(prepared.body))) throw new ObjectsApiError('unavailable');
      // "Ready in Messages" only once the phone took it.
      if (prepared.status === 'ready') {
        const opening = await messageHost.open(prepared.to, prepared.body);
        next = opening === 'refused' ? {...asked, state: 'refused'} : {...asked, state: opening === 'opened' ? 'ready' : 'written', to: prepared.to, body: prepared.body};
      } else {
        next = {...asked, state: prepared.status};
      }
    } catch {
      next = {...asked, state: 'failed'};
    }
    setOutcome(next);
    return t(messageNotices[next.state]);
  };
  return {
    outcome,
    busy,
    said,
    clear: () => { setOutcome(null); setSaid(''); },
    run: (object, record, action) => guarded(() => write({object, record, action}), null),
    reopen: () => guarded(async () => {
      if (!outcome || !('to' in outcome)) return;
      const opening = await messageHost.open(outcome.to, outcome.body);
      const next: MessageOutcome = opening === 'refused' ? {object: outcome.object, record: outcome.record, action: outcome.action, state: 'refused'} : {...outcome, state: opening === 'opened' ? 'ready' : 'written'};
      setOutcome(next);
      setSaid(t(messageNotices[next.state]));
    }, undefined),
    retry: () => guarded(async () => {
      if (!outcome || outcome.state !== 'failed') return;
      setSaid(await write(outcome) ?? '');
    }, undefined),
  };
}

/** The notice of a prepared message for `record`, with the way back to Messages or the way to try again. */
export function PreparedMessageNotice({messages, record, className}: {messages: PreparedMessages; record: string; className?: string}) {
  const t = useT();
  const {outcome, busy} = messages;
  if (!outcome || outcome.record !== record) return null;
  const control = (label: MessageId, press: () => Promise<void>) => <button type="button" className="ui-button ui-button--secondary ui-button--medium today-action" aria-disabled={busy || undefined} aria-busy={busy || undefined} onClick={() => { if (!busy) void press(); }}>
    <span><ChatText aria-hidden="true" />{t(label)}</span>
  </button>;
  return <div className={`action-message-notice action-message-notice--${outcome.state}${className ? ` ${className}` : ''}`}>
    <p>{t(messageNotices[outcome.state])}</p>
    {(outcome.state === 'ready' || outcome.state === 'written') && control('today.next.message_open', messages.reopen)}
    {outcome.state === 'failed' && control('today.next.message_retry', messages.retry)}
    <span className="sr-only" aria-live="polite">{messages.said}</span>
  </div>;
}
