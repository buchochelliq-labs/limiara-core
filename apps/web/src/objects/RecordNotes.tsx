import {Microphone, PencilSimple} from '@phosphor-icons/react';
import React, {createContext, useContext, useEffect, useId, useRef, useState} from 'react';
import {Alert, Button, Modal} from '../components/ui';
import {inDeviceShell} from '../device/session';
import {createSpeechClient, SpeechError, type SpeechClient, type SpeechFailure} from '../device/speech';
import {useLanguage, useT, type MessageId} from '../i18n';
import {ObjectsApiError, type ObjectDescription, type ObjectRecord, type ObjectsClient} from './api';
import {issueMessage} from './issues';

// The standard Notes field on a record's page (ADR 0051 §4): stored on the
// record like its name, with the record's access, and saved through the
// ordinary record update with the record's version. Notes are untrusted
// text: React renders them as text, never as markup.

/** The platform's long-text limit, which Notes keep (counted in characters, as the server counts them). */
export const NOTES_MAX_CHARS = 32_768;

/** Characters as the server counts them: code points, after trimming. */
export function notesLength(text: string): number {
  return [...text.trim()].length;
}

/**
 * The shell's speech (ADR 0051 §2), or null where there is none: in a
 * browser no microphone is offered at all. Tests provide their own.
 */
export const SpeechContext = createContext<SpeechClient | null>(inDeviceShell() ? createSpeechClient() : null);

/** The first word of the member's display name, as a voice note is signed (ADR 0051 §4). */
export function firstName(displayName: string): string {
  return displayName.trim().split(/\s+/)[0] ?? '';
}

/** The start of a voice note's paragraph: its date and time in the member's locale, then the member. */
export function voiceNoteStamp(at: Date, locale: string, name: string, format: (date: string, time: string, name: string) => string): string {
  const date = new Intl.DateTimeFormat(locale, {day: 'numeric', month: 'short'}).format(at);
  const time = new Intl.DateTimeFormat(locale, {hour: '2-digit', minute: '2-digit'}).format(at);
  return format(date, time, name);
}

/** The notes with a voice note added at the end, on a new paragraph, never over what is there. */
export function appendVoiceNote(notes: string | null | undefined, stamp: string, text: string): string {
  const paragraph = `${stamp} ${text.trim()}`;
  const before = (notes ?? '').trim();
  return before ? `${before}\n\n${paragraph}` : paragraph;
}

const speechMessages: Record<SpeechFailure, MessageId> = {
  denied: 'objects.notes.voice.denied',
  unavailable: 'objects.notes.voice.unavailable',
  busy: 'objects.notes.voice.busy',
  failed: 'objects.notes.voice.failed',
};

type Translate = ReturnType<typeof useT>;

/** A failed notes save as the member reads it, the same cases as the record form. */
export function notesProblem(reason: unknown, t: Translate): string {
  if (reason instanceof ObjectsApiError) {
    const issue = reason.issues.find(item => item.field === 'notes') ?? reason.issues[0];
    if (issue?.code === 'records.value_too_long') return t('objects.notes.too_long', {max: NOTES_MAX_CHARS});
    // Notes turned off meanwhile: the server no longer knows the field.
    if (issue?.code === 'records.field_unknown') return t('objects.notes.turned_off');
    if (reason.reason === 'invalid' && issue) return issueMessage(issue, t);
    if (reason.code === 'records.version_conflict') return t('objects.notes.conflict');
    if (reason.reason === 'denied') return t('objects.notes.denied');
  }
  return t('objects.notes.failed');
}

/** Whether the shell can recognise the member's language on this device; false until it answers. */
function useSpeechAvailable(speech: SpeechClient | null, language: string, wanted: boolean): boolean {
  const [available, setAvailable] = useState(false);
  useEffect(() => {
    setAvailable(false);
    if (!speech || !wanted) return;
    const controller = new AbortController();
    speech.available(language, controller.signal)
      .then(value => { if (!controller.signal.aborted) setAvailable(value); })
      .catch(() => undefined);
    return () => controller.abort();
  }, [speech, language, wanted]);
  return available;
}

export type RecordNotesProps = {
  client: Pick<ObjectsClient, 'updateRecord' | 'getRecord'>;
  object: ObjectDescription;
  record: ObjectRecord;
  canEdit: boolean;
  /** The member's display name, to sign a voice note. */
  memberName: string;
  onSaved: (record: ObjectRecord, notice: string) => void;
};

/** The Notes section of a record's page: shown only while the object has Notes on. */
export function RecordNotes({client, object, record, canEdit, memberName, onSaved}: RecordNotesProps) {
  const t = useT();
  const {language} = useLanguage();
  const speech = useContext(SpeechContext);
  const editable = canEdit && !record.isDeleted;
  const voice = useSpeechAvailable(speech, language, editable && object.notesEnabled);
  const [editing, setEditing] = useState(false);
  const [listening, setListening] = useState(false);
  const headingId = useId();
  if (!object.notesEnabled) return null;
  const notes = record.notes ?? '';
  return <section className="object-section record-notes" aria-labelledby={headingId}>
    <div className="object-section__header">
      <h2 id={headingId}>{t('objects.notes.title')}</h2>
      {editable && !editing && <div className="record-notes__actions">
        {voice && speech && <Button size="small" variant="secondary" aria-haspopup="dialog" onClick={() => setListening(true)}><Microphone aria-hidden="true" weight="bold" />{t('objects.notes.voice')}</Button>}
        <Button size="small" variant="secondary" onClick={() => setEditing(true)}><PencilSimple aria-hidden="true" weight="bold" />{t('objects.notes.edit')}</Button>
      </div>}
    </div>
    {editing
      ? <NotesEditor client={client} object={object} record={record} onCancel={() => setEditing(false)} onSaved={saved => { setEditing(false); onSaved(saved, t('objects.notes.saved')); }} />
      : notes
        ? <div className="record-notes__text">{notes}</div>
        : <p className="record-notes__empty">{editable ? t('objects.notes.empty_editable') : t('objects.notes.empty')}</p>}
    {listening && speech && <VoiceNote client={client} object={object} record={record} speech={speech} memberName={memberName} onClose={() => setListening(false)} onSaved={saved => { setListening(false); onSaved(saved, t('objects.notes.voice.added')); }} />}
  </section>;
}

function NotesEditor({client, object, record, onCancel, onSaved}: {client: Pick<ObjectsClient, 'updateRecord'>; object: ObjectDescription; record: ObjectRecord; onCancel: () => void; onSaved: (record: ObjectRecord) => void}) {
  const t = useT();
  const [text, setText] = useState(record.notes ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const id = useId();
  const length = notesLength(text);
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    setSaving(true);
    setError('');
    try {
      // The ordinary update with the record's version: a change made meanwhile is refused, never overwritten.
      const saved = await client.updateRecord(object.apiName, record.id, record.version, {notes: text.trim() ? text : null});
      onSaved({...saved, rights: saved.rights ?? record.rights});
    } catch (reason) {
      setError(notesProblem(reason, t));
    } finally {
      setSaving(false);
    }
  };
  return <form className="object-form record-notes__form" onSubmit={event => void save(event)} noValidate aria-busy={saving || undefined}>
    {error && <Alert variant="danger" title={error} />}
    <div className="ui-field">
      <label className="ui-field__label" htmlFor={id}>{t('objects.notes.title')}</label>
      <textarea id={id} className="ui-field__control object-textarea record-notes__input" value={text} autoFocus aria-invalid={error ? true : undefined} aria-describedby={`${id}-count`} onChange={event => setText(event.target.value)} />
      <span id={`${id}-count`} className={length > NOTES_MAX_CHARS ? 'ui-field__error' : 'ui-field__description'}>{t('objects.notes.count', {count: length, max: NOTES_MAX_CHARS})}</span>
    </div>
    <div className="object-page__actions">
      <Button type="submit" loading={saving}>{t('objects.notes.save')}</Button>
      <Button type="button" variant="quiet" disabled={saving} onClick={onCancel}>{t('common.cancel')}</Button>
    </div>
  </form>;
}

type Listen = {phase: 'listening'} | {phase: 'heard'} | {phase: 'failed'; message: string} | {phase: 'saving'};

function VoiceNote({client, object, record, speech, memberName, onClose, onSaved}: {client: Pick<ObjectsClient, 'updateRecord' | 'getRecord'>; object: ObjectDescription; record: ObjectRecord; speech: SpeechClient; memberName: string; onClose: () => void; onSaved: (record: ObjectRecord) => void}) {
  const t = useT();
  const {language, formatLocale} = useLanguage();
  const [state, setState] = useState<Listen>({phase: 'listening'});
  const [text, setText] = useState('');
  const [error, setError] = useState('');
  const [attempt, setAttempt] = useState(0);
  const id = useId();
  // A listen that ends after Cancel is dropped: its text is never shown or kept.
  const open = useRef(true);
  // Whether a listen is under way in the shell: one left running would keep the microphone on and the shell busy.
  const listening = useRef(false);
  useEffect(() => () => {
    open.current = false;
    // The dialog going away for any reason (Cancel, leaving the page) ends a listen under way.
    if (listening.current) { listening.current = false; void speech.stop(); }
  }, [speech]);

  useEffect(() => {
    let current = true;
    setState({phase: 'listening'});
    setError('');
    listening.current = true;
    speech.listen(language)
      .finally(() => { if (current) listening.current = false; })
      .then(heard => {
        if (!current || !open.current) return;
        if (heard === null) { setState({phase: 'failed', message: t('objects.notes.voice.nothing')}); return; }
        setText(heard);
        setState({phase: 'heard'});
      })
      .catch(reason => {
        if (!current || !open.current) return;
        setState({phase: 'failed', message: t(speechMessages[reason instanceof SpeechError ? reason.reason : 'failed'])});
      });
    return () => { current = false; };
  }, [speech, language, attempt, t]);

  const stamp = (at: Date) => voiceNoteStamp(at, formatLocale, firstName(memberName), (date, time, name) => t.accessibleName('objects.notes.voice.stamp', {date, time, name}));
  // Stored in the notes rather than drawn: without bidi isolates, and with none taken from the member's name.
  const tooLong = (notes: string | null | undefined) => notesLength(appendVoiceNote(notes, stamp(new Date()), text)) > NOTES_MAX_CHARS;
  const over = state.phase === 'heard' && text.trim() !== '' && tooLong(record.notes);

  const cancel = () => {
    open.current = false;
    if (listening.current) { listening.current = false; void speech.stop(); }
    onClose();
  };

  const add = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!text.trim() || over) return;
    setState({phase: 'saving'});
    setError('');
    const paragraph = stamp(new Date());
    try {
      let base = record;
      let saved: ObjectRecord;
      try {
        saved = await client.updateRecord(object.apiName, base.id, base.version, {notes: appendVoiceNote(base.notes, paragraph, text)});
      } catch (reason) {
        if (!(reason instanceof ObjectsApiError && reason.code === 'records.version_conflict')) throw reason;
        // Changed meanwhile: the note is added to the newer text, never over it (ADR 0051 §4).
        base = await client.getRecord(object.apiName, record.id);
        if (base.rights && !base.rights.edit) throw new ObjectsApiError('denied');
        const next = appendVoiceNote(base.notes, paragraph, text);
        if (notesLength(next) > NOTES_MAX_CHARS) { setError(t('objects.notes.voice.too_long', {max: NOTES_MAX_CHARS})); setState({phase: 'heard'}); return; }
        saved = await client.updateRecord(object.apiName, base.id, base.version, {notes: next});
      }
      onSaved({...saved, rights: saved.rights ?? base.rights ?? record.rights});
    } catch (reason) {
      setError(notesProblem(reason, t));
      setState({phase: 'heard'});
    }
  };

  return <Modal title={t('objects.notes.voice')} busy={state.phase === 'saving'} onClose={cancel}>
    <form className="object-form record-notes__voice" onSubmit={event => void add(event)} noValidate aria-busy={state.phase === 'saving' || undefined}>
      {state.phase === 'listening' && <>
        <p className="record-notes__listening" role="status"><span className="record-notes__pulse" aria-hidden="true"><Microphone weight="fill" /></span>{t('objects.notes.voice.listening')}</p>
        <div className="object-page__actions">
          <Button type="button" onClick={() => void speech.stop()}>{t('common.done')}</Button>
          <Button type="button" variant="quiet" onClick={cancel}>{t('common.cancel')}</Button>
        </div>
      </>}
      {state.phase === 'failed' && <>
        <Alert variant="warning" title={state.message} />
        <div className="object-page__actions">
          <Button type="button" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button>
          <Button type="button" variant="quiet" onClick={cancel}>{t('common.cancel')}</Button>
        </div>
      </>}
      {(state.phase === 'heard' || state.phase === 'saving') && <>
        {error && <Alert variant="danger" title={error} />}
        <div className="ui-field">
          <label className="ui-field__label" htmlFor={id}>{t('objects.notes.voice.heard_label')}</label>
          <textarea id={id} className={over ? 'ui-field__control ui-field__control--error object-textarea' : 'ui-field__control object-textarea'} value={text} disabled={state.phase === 'saving'} aria-invalid={over || undefined} aria-describedby={over ? `${id}-over` : undefined} onChange={event => setText(event.target.value)} />
          {over && <span id={`${id}-over`} className="ui-field__error">{t('objects.notes.voice.too_long', {max: NOTES_MAX_CHARS})}</span>}
        </div>
        <div className="object-page__actions">
          <Button type="submit" loading={state.phase === 'saving'} disabled={!text.trim() || over}>{t('objects.notes.voice.add')}</Button>
          <Button type="button" variant="quiet" disabled={state.phase === 'saving'} onClick={cancel}>{t('common.cancel')}</Button>
        </div>
      </>}
      <p className="object-form__meta">{t('objects.notes.voice.hint')}</p>
    </form>
  </Modal>;
}
