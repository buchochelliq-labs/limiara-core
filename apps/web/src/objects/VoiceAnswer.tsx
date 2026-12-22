import {Microphone} from '@phosphor-icons/react';
import {useEffect, useId, useRef, useState, type ReactNode} from 'react';
import {Alert, Button} from '../components/ui';
import {SpeechError, type SpeechFailure} from '../device/speech';
import {useSpeech} from '../device/speechContext';
import {useLanguage, useT, type MessageId} from '../i18n';
import {ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectsClient} from './api';
import {toApiValue, type DraftValue} from './formValues';
import {issueMessage} from './issues';
import {isVoiceRead, readVoiceValue, splitByLabel, voiceLanguage, type Unread} from './voiceRead';

// Voice answers in a guided create (ADR 0051 §3): a microphone beside a
// step's first field. The phone listens, on the device only, and keeps no
// audio; the member sees what it heard and can change it, then confirms.
// Only then does the step fill, with each value read by plain code
// (voiceRead.ts) and shown in its field, editable, checked as a typed one
// is. Nothing is saved: the step's own Next and the review's Create do
// that. The transcript is untrusted text, rendered as text.

/** A field a voice answer may fill, by the key the step keeps it under. */
export type VoiceField = {key: string; label: string; field: ObjectField | null; object: ObjectDescription};

/** What a field's value failed, by its key: the value the check was for, and the message a typed value gets. */
export type VoiceCheck = {value: DraftValue; message: string};

export type VoiceTarget =
  /** The transcript fills the step's fields. */
  | {kind: 'fields'; fields: readonly VoiceField[]; onFill: (values: Record<string, DraftValue>) => void; onChecked: (checks: Record<string, VoiceCheck | null>) => void}
  /** The transcript becomes the step's search text (`pick_or_create` and `place`). */
  | {kind: 'search'; onSearch: (text: string) => void};

const speechMessages: Record<SpeechFailure, MessageId> = {
  denied: 'guided.voice.denied',
  unavailable: 'guided.voice.unavailable',
  busy: 'guided.voice.busy',
  failed: 'guided.voice.failed',
};

const unreadMessages: Record<Unread | 'not_heard', MessageId> = {
  not_read: 'guided.voice.unread.not_read',
  language: 'guided.voice.unread.language',
  number: 'guided.voice.unread.number',
  date: 'guided.voice.unread.date',
  time: 'guided.voice.unread.time',
  phone: 'guided.voice.unread.phone',
  email: 'guided.voice.unread.email',
  boolean: 'guided.voice.unread.boolean',
  option_none: 'guided.voice.unread.option_none',
  option_tie: 'guided.voice.unread.option_tie',
  not_heard: 'guided.voice.unread.not_heard',
};

/** Whether the member's locale writes a date day first (5/1 is 5 January). */
export function dayFirst(locale: string): boolean {
  try {
    const parts = new Intl.DateTimeFormat(locale, {day: 'numeric', month: 'numeric'}).formatToParts(new Date(2020, 11, 31));
    return parts.findIndex(part => part.type === 'day') < parts.findIndex(part => part.type === 'month');
  } catch {
    return true;
  }
}

/** Whether a step's fields hold one a voice answer can fill: the microphone is offered only then. */
export function hasVoiceField(fields: readonly VoiceField[]): boolean {
  return fields.some(item => isVoiceRead(item.field) && (item.field === null || item.field.access?.edit !== false));
}

type Phase = {kind: 'idle'} | {kind: 'listening'} | {kind: 'failed'; message: string} | {kind: 'heard'};
type Outcome = {filled: string[]; left: {label: string; reason: Unread | 'not_heard'; heard: string}[]};

/**
 * The microphone beside a step's first field (`children`), and what it
 * heard below it. Without speech for the member's language on this
 * device, only the field is shown.
 */
export function VoiceAnswer({client, step, target, children}: {client: Pick<ObjectsClient, 'checkValue'>; step: string; target: VoiceTarget; children: ReactNode}) {
  const t = useT();
  const {language, formatLocale} = useLanguage();
  const speech = useSpeech(language);
  const [phase, setPhase] = useState<Phase>({kind: 'idle'});
  const [text, setText] = useState('');
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [attempt, setAttempt] = useState(0);
  const id = useId();
  // A listen that ends after Cancel, or after the step is left, is dropped: its text is never shown or kept.
  const listen = useRef(0);
  // Whether a listen is under way in the shell: one left running would keep the microphone on and the shell busy.
  const listening = useRef(false);
  /** Ends a listen under way, and only one: a listen that has ended needs no stop. */
  const stopListening = () => {
    if (!listening.current || !speech) return;
    listening.current = false;
    void speech.stop();
  };
  // The step going away for any reason (Next, Back, the full form, closing the wizard) ends a listen under way.
  const unmountStop = useRef(stopListening);
  unmountStop.current = stopListening;
  useEffect(() => () => { listen.current += 1; unmountStop.current(); }, []);

  useEffect(() => {
    if (!speech || phase.kind !== 'listening') return;
    const mine = ++listen.current;
    listening.current = true;
    speech.listen(language)
      .finally(() => { if (listen.current === mine) listening.current = false; })
      .then(heard => {
        if (listen.current !== mine) return;
        if (heard === null) { setPhase({kind: 'failed', message: t('guided.voice.nothing')}); return; }
        setText(heard);
        setPhase({kind: 'heard'});
      })
      .catch(reason => {
        if (listen.current !== mine) return;
        setPhase({kind: 'failed', message: t(speechMessages[reason instanceof SpeechError ? reason.reason : 'failed'])});
      });
    // Runs once per listen: a new attempt is a new listen.
  }, [speech, attempt, phase.kind === 'listening']);

  if (target.kind === 'fields' && !hasVoiceField(target.fields)) return <>{children}</>;
  if (!speech) return <>{children}</>;

  const start = () => {
    setText('');
    setOutcome(null);
    setPhase({kind: 'listening'});
    setAttempt(value => value + 1);
  };
  const cancel = () => {
    stopListening();
    listen.current += 1;
    setText('');
    setPhase({kind: 'idle'});
  };

  const use = (event: React.FormEvent) => {
    event.preventDefault();
    const heard = text.trim();
    if (!heard) return;
    setText('');
    setPhase({kind: 'idle'});
    if (target.kind === 'search') {
      target.onSearch(heard);
      return;
    }
    const context = {language: voiceLanguage(language), now: new Date(), dayFirst: dayFirst(formatLocale)};
    const fields = target.fields.filter(item => item.field === null || item.field.access?.edit !== false);
    const said = splitByLabel(heard, fields.map(item => ({key: item.key, label: item.label})));
    const values: Record<string, DraftValue> = {};
    const result: Outcome = {filled: [], left: []};
    for (const item of fields) {
      const part = said.get(item.key);
      if (part === undefined) {
        if (fields.length > 1 && isVoiceRead(item.field)) result.left.push({label: item.label, reason: 'not_heard', heard: ''});
        continue;
      }
      const reading = readVoiceValue(item.field, part, context);
      if (reading.ok) {
        values[item.key] = reading.value;
        result.filled.push(item.label);
      } else {
        result.left.push({label: item.label, reason: reading.reason, heard: part});
      }
    }
    target.onFill(values);
    setOutcome(result);
    void check(fields, values).then(target.onChecked);
  };

  /** Each value checked as a save checks a typed one; a phone number checks itself as it shows. */
  const check = async (fields: readonly VoiceField[], values: Record<string, DraftValue>) => {
    const checks: Record<string, VoiceCheck | null> = {};
    await Promise.all(fields.map(async item => {
      const value = values[item.key];
      if (value === undefined || !item.field || item.field.type === 'phone') return;
      try {
        await client.checkValue(item.object.apiName, item.field.apiName, toApiValue(item.field, value));
        checks[item.key] = null;
      } catch (reason) {
        const issue = reason instanceof ObjectsApiError && reason.reason === 'invalid' ? reason.issues.find(entry => entry.field === item.field?.apiName) ?? reason.issues[0] : undefined;
        // A check that cannot reach the server says nothing: the save checks again.
        checks[item.key] = issue ? {value, message: issueMessage(issue, t)} : null;
      }
    }));
    return checks;
  };

  const list = (labels: string[]) => {
    try {
      return new Intl.ListFormat(formatLocale, {type: 'conjunction'}).format(labels);
    } catch {
      return labels.join(', ');
    }
  };
  const several = target.kind === 'fields' && target.fields.length > 1;

  return <div className="guided__voice">
    <div className={phase.kind === 'idle' ? 'guided__voice-row' : undefined}>
      <div className="guided__voice-field">{children}</div>
      {phase.kind === 'idle' && <Button type="button" size="small" variant="secondary" className="guided__voice-button" aria-label={t.accessibleName('guided.voice.speak_label', {step})} onClick={start}>
        <Microphone aria-hidden="true" weight="bold" />{t('guided.voice.speak')}
      </Button>}
    </div>
    {phase.kind === 'listening' && <div className="guided__voice-panel">
      <p className="guided__voice-listening" role="status"><span className="guided__voice-pulse" aria-hidden="true"><Microphone weight="fill" /></span>{t('guided.voice.listening')}</p>
      {several && <p className="guided__note">{t('guided.voice.say_names')}</p>}
      <p className="guided__note">{t('guided.voice.private')}</p>
      <div className="guided__actions">
        <Button type="button" size="small" onClick={stopListening}>{t('common.done')}</Button>
        <Button type="button" size="small" variant="quiet" onClick={cancel}>{t('common.cancel')}</Button>
      </div>
    </div>}
    {phase.kind === 'failed' && <div className="guided__voice-panel">
      <Alert variant="warning" title={phase.message} />
      <p className="guided__note">{t('guided.voice.private')}</p>
      <div className="guided__actions">
        <Button type="button" size="small" onClick={start}>{t('common.try_again')}</Button>
        <Button type="button" size="small" variant="quiet" onClick={cancel}>{t('common.cancel')}</Button>
      </div>
    </div>}
    {phase.kind === 'heard' && <form className="guided__voice-panel" onSubmit={use} noValidate>
      <div className="ui-field">
        <label className="ui-field__label" htmlFor={id}>{t('guided.voice.heard_label')}</label>
        <textarea id={id} className="ui-field__control object-textarea guided__voice-text" value={text} aria-describedby={`${id}-hint`} onChange={event => setText(event.target.value)} />
        <span id={`${id}-hint`} className="ui-field__description">{t(target.kind === 'search' ? 'guided.voice.heard_search' : 'guided.voice.heard_fill')}</span>
      </div>
      <p className="guided__note">{t('guided.voice.private')}</p>
      <div className="guided__actions">
        <Button type="submit" size="small" disabled={!text.trim()}>{t(target.kind === 'search' ? 'guided.voice.search' : 'guided.voice.fill')}</Button>
        <Button type="button" size="small" variant="quiet" onClick={cancel}>{t('common.cancel')}</Button>
      </div>
    </form>}
    {phase.kind === 'idle' && outcome && <div className="guided__voice-outcome" role="status">
      <p className="guided__note">{outcome.filled.length > 0 ? t('guided.voice.filled', {fields: list(outcome.filled)}) : t('guided.voice.none_filled')}</p>
      {outcome.left.length > 0 && <ul className="guided__voice-left">
        {outcome.left.map(item => <li key={item.label}>{t(unreadMessages[item.reason], {field: item.label, heard: item.heard})}</li>)}
      </ul>}
    </div>}
  </div>;
}
