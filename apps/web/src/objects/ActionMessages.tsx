import React, {useEffect, useId, useRef, useState} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {useLanguage, useT, type MessageId} from '../i18n';
import {ObjectsApiError, type ActionMessageTemplate, type MergeField, type ObjectDescription, type ObjectsClient} from './api';

type Client = Pick<ObjectsClient, 'actionMessages' | 'updateActionMessage'>;
type Load = {status: 'loading'} | {status: 'ready'; templates: ActionMessageTemplate[]} | {status: 'denied'} | {status: 'failed'};

/** The plugin's text in the member's language: theirs, their language without its region, or English. */
export function defaultMessage(template: ActionMessageTemplate, language: string): string {
  const base = language.split('-')[0] ?? language;
  const sameLanguage = Object.keys(template.defaults).find(locale => locale.split('-')[0] === base);
  return template.defaults[language] ?? template.defaults[base] ?? (sameLanguage ? template.defaults[sameLanguage] : undefined) ?? template.defaults.en ?? Object.values(template.defaults)[0] ?? '';
}

const errorCodes: Record<string, MessageId> = {
  'quick_actions.message_template_invalid': 'objects.messages.error_invalid',
  'quick_actions.message_field_unknown': 'objects.messages.error_field',
};

/**
 * The messages an object's actions prepare for the member to send from
 * their own phone (ADR 0041 §9), such as a visit's On my way. The
 * workspace may replace the plugin's text with its own; the engine checks
 * it when it is saved, and writes each message as the member who sends it.
 * An object whose actions prepare none shows nothing.
 */
export function ActionMessages({client, object}: {client: Client; object: ObjectDescription}) {
  const t = useT();
  const headingId = useId();
  const [load, setLoad] = useState<Load>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (!client.actionMessages) { setLoad({status: 'ready', templates: []}); return; }
    const controller = new AbortController();
    setLoad({status: 'loading'});
    client.actionMessages(object.apiName, controller.signal)
      .then(templates => { if (!controller.signal.aborted) setLoad({status: 'ready', templates}); })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return;
        // An object with no such route (an older server) simply has none.
        if (error instanceof ObjectsApiError && error.reason === 'missing') setLoad({status: 'ready', templates: []});
        else setLoad({status: error instanceof ObjectsApiError && error.reason === 'denied' ? 'denied' : 'failed'});
      });
    return () => controller.abort();
  }, [client, object.apiName, attempt]);
  if (load.status === 'ready' && load.templates.length === 0) return null;
  const replace = (saved: ActionMessageTemplate) => setLoad(current => current.status === 'ready' ? {status: 'ready', templates: current.templates.map(item => item.action === saved.action ? saved : item)} : current);
  return <section className="object-section" aria-labelledby={headingId}>
    <div className="object-section__header"><h2 id={headingId}>{t('objects.messages.title')}</h2></div>
    <p>{t('objects.messages.intro')}</p>
    {load.status === 'loading' && <Skeleton label={t('objects.messages.loading')} lines={3} />}
    {load.status === 'denied' && <Alert variant="warning" title={t('objects.messages.denied')} />}
    {load.status === 'failed' && <div className="object-page__state"><Alert variant="danger" title={t('objects.messages.load_failed')}>{t('objects.messages.try_again_soon')}</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('objects.messages.retry')}</Button></div>}
    {load.status === 'ready' && load.templates.map(template => <MessageForm key={template.action} client={client} object={object} template={template} onSaved={replace} onStale={() => setAttempt(value => value + 1)} />)}
  </section>;
}

function mergeLabel(field: MergeField, t: ReturnType<typeof useT>): string {
  switch (field.kind) {
    case 'member_first_name': return t('objects.messages.field_member_first_name');
    case 'member_name': return t('objects.messages.field_member_name');
    case 'workspace_name': return t('objects.messages.field_workspace_name');
    case 'field': return field.via ? t('objects.messages.field_via', {via: field.via, label: field.label ?? ''}) : field.label ?? field.token;
  }
}

function MessageForm({client, object, template, onSaved, onStale}: {client: Client; object: ObjectDescription; template: ActionMessageTemplate; onSaved: (saved: ActionMessageTemplate) => void; onStale: () => void}) {
  const t = useT();
  const {language} = useLanguage();
  const id = useId();
  const area = useRef<HTMLTextAreaElement>(null);
  const shown = template.body ?? defaultMessage(template, language);
  // What the member typed; until they type, the text follows what is saved.
  const [draft, setDraft] = useState<string | null>(null);
  const text = draft ?? shown;
  const setText = (value: string) => setDraft(value);
  const [busy, setBusy] = useState<'save' | 'reset' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState('');
  const length = Array.from(text).length;
  const tooLong = length > template.maxTemplateLength;
  const blank = text.trim() === '';
  const problem = tooLong ? t('objects.messages.error_long', {max: template.maxTemplateLength}) : error;
  const insert = (token: string) => {
    const element = area.current;
    const start = element?.selectionStart ?? text.length;
    const end = element?.selectionEnd ?? text.length;
    setText(`${text.slice(0, start)}${token}${text.slice(end)}`);
    setError(null);
    requestAnimationFrame(() => { element?.focus(); element?.setSelectionRange(start + token.length, start + token.length); });
  };
  const save = async (body: string | null) => {
    if (!client.updateActionMessage) return;
    setBusy(body === null ? 'reset' : 'save');
    setError(null);
    setNotice('');
    try {
      const saved = await client.updateActionMessage(object.apiName, template.action, template.version, body);
      setNotice(t(body === null ? 'objects.messages.reset_done' : 'objects.messages.saved'));
      setDraft(null);
      onSaved(saved);
    } catch (reason) {
      if (reason instanceof ObjectsApiError && reason.reason === 'invalid') {
        const code = reason.issues.map(issue => issue.code).find(found => found in errorCodes);
        setError(t(code ? errorCodes[code] as MessageId : 'objects.messages.error_invalid'));
      } else if (reason instanceof ObjectsApiError && reason.reason === 'conflict') {
        setError(t('objects.messages.error_conflict'));
        onStale();
      } else if (reason instanceof ObjectsApiError && reason.reason === 'denied') {
        setError(t('objects.messages.denied'));
      } else {
        setError(t('objects.messages.error_failed'));
      }
    } finally {
      setBusy(null);
    }
  };
  return <form className="object-form action-message" noValidate onSubmit={event => { event.preventDefault(); if (!tooLong && !blank) void save(text.trim()); }}>
    <div className="ui-field">
      <label className="ui-field__label" htmlFor={`${id}-text`}>{t('objects.messages.label', {action: template.label})}</label>
      <textarea ref={area} id={`${id}-text`} className="ui-field__control action-message__text" rows={5} dir="auto" value={text} disabled={busy !== null}
        aria-invalid={problem ? true : undefined} aria-describedby={`${id}-hint ${id}-count${problem ? ` ${id}-error` : ''}`}
        onChange={event => { setText(event.currentTarget.value); setError(null); setNotice(''); }} />
      <span className="ui-field__description" id={`${id}-hint`}>{t('objects.messages.hint', {max: template.maxLength})}</span>
      <span className="ui-field__description" id={`${id}-count`}>{t('objects.messages.count', {count: length, max: template.maxTemplateLength})} · {t(template.body === null ? 'objects.messages.using_default' : 'objects.messages.using_own')}</span>
      {problem && <span className="ui-field__error" id={`${id}-error`} role="alert">{problem}</span>}
    </div>
    {template.mergeFields.length > 0 && <div className="action-message__fields" role="group" aria-labelledby={`${id}-fields`}>
      <span className="ui-field__label" id={`${id}-fields`}>{t('objects.messages.add_detail')}</span>
      <div className="action-message__chips">{template.mergeFields.map(field => <Button key={field.token} type="button" size="small" variant="secondary" disabled={busy !== null} onClick={() => insert(field.token)}>{mergeLabel(field, t)}</Button>)}</div>
    </div>}
    <div className="object-page__actions">
      <Button type="submit" variant="primary" loading={busy === 'save'} disabled={busy !== null || tooLong || blank || text.trim() === shown.trim()}>{t('objects.messages.save')}</Button>
      {template.body !== null && <Button type="button" variant="secondary" loading={busy === 'reset'} disabled={busy !== null} onClick={() => void save(null)}>{t('objects.messages.reset')}</Button>}
    </div>
    <p className="sr-only" role="status">{notice}</p>
    {notice && <p className="object-form__meta" aria-hidden="true">{notice}</p>}
  </form>;
}
