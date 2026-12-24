import {useCallback, useContext, useEffect, useId, useState, type RefObject} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {ReminderError, remindersChangedEvent, type ReminderChange, type ReminderFailure, type ReminderOffer, type ReminderState} from '../device/reminders';
import {RemindersContext} from '../device/remindersContext';
import {useLanguage, useT} from '../i18n';
import {useExplanationFocus} from './useExplanationFocus';

export const reminderSettingsRoute = '/settings/reminders';

/** The setting's state, for the settings list: undefined while it loads. */
export function useReminderState(): ReminderState | undefined {
  const client = useContext(RemindersContext);
  const {language} = useLanguage();
  const [state, setState] = useState<ReminderState>();
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    // A read that failed leaves the list without the link; the next visit reads again.
    void client.state(language, controller.signal).then(next => { if (!controller.signal.aborted) setState(next); }, () => undefined);
    return () => controller.abort();
  }, [client, language]);
  return state;
}

/**
 * Settings → Reminders (ADR 0054 §7): the member's own switches on this
 * phone, off until they turn one on, and how long before they are
 * reminded. Each switch is something the open workspace's plugins declare;
 * its words are the plugin's. The page says exactly what a notice says
 * before anything is turned on, and explains before the phone asks its own
 * question. Nobody else can turn one on.
 */
export function ReminderSettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const client = useContext(RemindersContext);
  const {language} = useLanguage();
  const [state, setState] = useState<ReminderState>();
  /** The one the member is turning on, while the page explains the phone's question. */
  const [explaining, setExplaining] = useState<string | null>(null);
  /** The one last explained: its switch takes the focus back. */
  const [explained, setExplained] = useState<string | null>(null);
  const explanation = useExplanationFocus(explaining !== null);
  const [busy, setBusy] = useState<string | null>(null);
  const [failed, setFailed] = useState<ReminderFailure | null>(null);
  // The read failed: said as that, with a way to try again, never as "this device cannot".
  const [unread, setUnread] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const explainId = useId();
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.reminders.title')}); }, [t]);
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    setUnread(false);
    void client.state(language, controller.signal).then(
      next => { if (!controller.signal.aborted) setState(next); },
      () => { if (!controller.signal.aborted) setUnread(true); },
    );
    return () => controller.abort();
  }, [client, language, attempt]);
  // The member may come back from the phone's own settings: what it allows is read again.
  useEffect(() => {
    const again = () => { if (document.visibilityState === 'visible') setAttempt(count => count + 1); };
    document.addEventListener('visibilitychange', again);
    return () => document.removeEventListener('visibilitychange', again);
  }, []);
  const change = useCallback(async (what: string, next: ReminderChange) => {
    if (!client) return;
    setBusy(what);
    setFailed(null);
    try {
      // The answer is worded in the notices' language, which this change made the page's.
      setState(await client.change({...next, language}));
      window.dispatchEvent(new Event(remindersChangedEvent));
    } catch (error) {
      const reason = error instanceof ReminderError ? error.reason : 'failed';
      setFailed(reason);
      // The phone was asked and said no: kept once the message is cleared, until it is read again.
      if (reason === 'off_in_system') setState(before => before && {...before, system: 'off_in_system'});
    } finally {
      setExplaining(null);
      setBusy(null);
    }
  }, [client, language]);
  const explain = (offer: ReminderOffer) => {
    setFailed(null);
    setExplained(offer.id);
    setExplaining(offer.id);
  };
  const press = (offer: ReminderOffer) => {
    if (!offer.enabled && state?.system === 'not_asked') explain(offer);
    else void change(offer.id, {reminder: offer.id, enabled: !offer.enabled});
  };
  const header = <header className="page-header"><div>
    <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
    <h1 ref={headingRef} tabIndex={-1}>{t('settings.reminders.title')}</h1>
    <p>{t('settings.reminders.intro')}</p>
  </div></header>;
  if (!client || state?.available === false) return <div className="content-canvas">{header}<p className="reminder-settings__note">{t('settings.reminders.unavailable')}</p></div>;
  if (!state && unread) return <div className="content-canvas">{header}<section className="reminder-settings">
    <Alert variant="danger" title={t('settings.reminders.load_failed_title')}>{t('settings.reminders.load_failed')}</Alert>
    <div><Button variant="secondary" onClick={() => setAttempt(count => count + 1)}>{t('common.try_again')}</Button></div>
  </section></div>;
  if (!state) return <div className="content-canvas">{header}<Skeleton label={t('settings.reminders.loading')} lines={3} /></div>;
  if (state.reminders.length === 0) return <div className="content-canvas">{header}<p className="reminder-settings__note">{t('settings.reminders.not_offered')}</p></div>;
  const offInSystem = failed === 'off_in_system' || state.system === 'off_in_system';
  // On, but the phone never asked the member: nothing can be shown until it does.
  const unasked = state.system === 'not_asked' && !offInSystem ? state.reminders.find(offer => offer.enabled) : undefined;
  return <div className="content-canvas">
    {header}
    <section className="reminder-settings" aria-busy={busy !== null || undefined}>
      {offInSystem && <Alert variant="warning" title={t('settings.reminders.off_in_system_title')}>{t('settings.reminders.off_in_system')}</Alert>}
      {unasked && <Alert variant="warning" title={t('settings.reminders.not_asked_title')}>
        <p>{t('settings.reminders.not_asked')}</p>
        {explaining === null && <Button variant="secondary" disabled={busy !== null} onClick={() => explain(unasked)}>{t('settings.reminders.allow')}</Button>}
      </Alert>}
      {failed === 'unavailable' && <Alert variant="warning" title={t('settings.reminders.failed_title')}>{t('settings.reminders.unavailable')}</Alert>}
      {failed === 'failed' && <Alert variant="danger" title={t('settings.reminders.failed_title')}>{t('settings.reminders.failed')}</Alert>}
      <ul className="reminder-settings__list">
        {state.reminders.map(offer => <li key={offer.id} className="reminder-settings__item">
          <div>
            <h2>{offer.setting}</h2>
            <p className="reminder-settings__state" role="status" aria-live="polite"><strong>{offer.enabled ? t('settings.reminders.on') : t('settings.reminders.off')}</strong></p>
            <p>{t('settings.reminders.says', {text: offer.text})}</p>
          </div>
          {explaining === offer.id
            ? <section className="reminder-settings__explain" aria-labelledby={explainId}>
              <h3 id={explainId} ref={explanation.headingRef} tabIndex={-1}>{t('settings.reminders.explain.title')}</h3>
              <p>{t('settings.reminders.explain.permission')}</p>
              <div className="reminder-settings__actions">
                <Button loading={busy === offer.id} onClick={() => void change(offer.id, {reminder: offer.id, enabled: true})}>{t('settings.reminders.explain.continue')}</Button>
                <Button variant="secondary" disabled={busy !== null} onClick={() => setExplaining(null)}>{t('common.cancel')}</Button>
              </div>
            </section>
            : <Button ref={explained === offer.id ? explanation.switchRef : undefined} variant={offer.enabled ? 'secondary' : 'primary'} loading={busy === offer.id} disabled={busy !== null && busy !== offer.id} aria-label={t.accessibleName(offer.enabled ? 'settings.reminders.turn_off_named' : 'settings.reminders.turn_on_named', {setting: offer.setting})} onClick={() => press(offer)}>{offer.enabled ? t('settings.reminders.turn_off') : t('settings.reminders.turn_on')}</Button>}
        </li>)}
      </ul>
      {state.reminders.some(offer => offer.enabled) && <form onSubmit={event => event.preventDefault()}>
        <Select label={t('settings.reminders.lead.label')} description={t('settings.reminders.lead.help')} value={String(state.leadMinutes)} disabled={busy !== null} onChange={event => void change('lead', {leadMinutes: Number(event.target.value)})}>
          {[...new Set([...state.leadOptions, state.leadMinutes])].sort((a, b) => a - b).map(minutes => <option key={minutes} value={minutes}>{t('settings.reminders.lead.option', {minutes})}</option>)}
        </Select>
      </form>}
      <p className="reminder-settings__note">{t('settings.reminders.private')}</p>
      <p className="reminder-settings__note">{t('settings.reminders.limit')}</p>
      <p className="reminder-settings__note">{t('settings.reminders.yours')}</p>
    </section>
  </div>;
}
