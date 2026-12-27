import {useCallback, useContext, useEffect, useState, type RefObject} from 'react';
import {Alert, Button, Skeleton} from '../components/ui';
import {ActivityError, activityChangedEvent, activityStages, type ActivityFailure, type ActivityOffer, type ActivityState} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {useLanguage, useT} from '../i18n';

export const activitySettingsRoute = '/settings/lock-screen';

/** The setting's state, for the settings list: undefined while it loads. */
export function useActivityState(): ActivityState | undefined {
  const client = useContext(ActivityContext);
  const {language} = useLanguage();
  const [state, setState] = useState<ActivityState>();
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
 * Settings → Lock screen (ADR 0054 §7): the member's own switches on this
 * phone, off until they turn one on. Each switch is something the open
 * workspace's plugins declare; its words are the plugin's. The page says
 * exactly what the lock screen will show before anything is turned on, and
 * nobody else can turn it on.
 */
export function ActivitySettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const client = useContext(ActivityContext);
  const {language} = useLanguage();
  const [state, setState] = useState<ActivityState>();
  const [busy, setBusy] = useState<string | null>(null);
  const [failed, setFailed] = useState<ActivityFailure | null>(null);
  // The read failed: said as that, with a way to try again, never as "this device cannot".
  const [unread, setUnread] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.lock_screen.title')}); }, [t]);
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
  const turn = useCallback(async (offer: ActivityOffer, enabled: boolean) => {
    if (!client) return;
    setBusy(offer.id);
    setFailed(null);
    try {
      await client.change({activity: offer.id, enabled, language});
      // Read again in the page's language: the answer to a change is in the lock screen's.
      setState(await client.state(language));
      window.dispatchEvent(new Event(activityChangedEvent));
    } catch (error) {
      setFailed(error instanceof ActivityError ? error.reason : 'failed');
    } finally {
      setBusy(null);
    }
  }, [client, language]);
  const header = <header className="page-header"><div>
    <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
    <h1 ref={headingRef} tabIndex={-1}>{t('settings.lock_screen.title')}</h1>
    <p>{t('settings.lock_screen.intro')}</p>
  </div></header>;
  if (!client || state?.available === false) return <div className="content-canvas">{header}<p className="activity-settings__note">{t('settings.lock_screen.unavailable')}</p></div>;
  if (!state && unread) return <div className="content-canvas">{header}<section className="activity-settings">
    <Alert variant="danger" title={t('settings.lock_screen.load_failed_title')}>{t('settings.lock_screen.load_failed')}</Alert>
    <div><Button variant="secondary" onClick={() => setAttempt(count => count + 1)}>{t('common.try_again')}</Button></div>
  </section></div>;
  if (!state) return <div className="content-canvas">{header}<Skeleton label={t('settings.lock_screen.loading')} lines={3} /></div>;
  if (state.activities.length === 0) return <div className="content-canvas">{header}<p className="activity-settings__note">{t('settings.lock_screen.not_offered')}</p></div>;
  // Said before any press (ADR 0054 §7): the switch would be refused.
  const offInSystem = failed === 'off_in_system' || state.system === 'off_in_system';
  return <div className="content-canvas">
    {header}
    <section className="activity-settings" aria-busy={busy !== null || undefined}>
      {offInSystem && <Alert variant="warning" title={t('settings.lock_screen.off_in_system_title')}>{t('settings.lock_screen.off_in_system')}</Alert>}
      {failed === 'unavailable' && <Alert variant="warning" title={t('settings.lock_screen.failed_title')}>{t('settings.lock_screen.unavailable')}</Alert>}
      {failed === 'failed' && <Alert variant="danger" title={t('settings.lock_screen.failed_title')}>{t('settings.lock_screen.failed')}</Alert>}
      <ul className="activity-settings__list">
        {state.activities.map(offer => <li key={offer.id} className="activity-settings__item">
          <div>
            <h2>{offer.setting}</h2>
            <p className="activity-settings__state" role="status" aria-live="polite"><strong>{offer.enabled ? t('settings.lock_screen.on') : t('settings.lock_screen.off')}</strong></p>
            {activityStages(offer).map(stage => <p key={stage.label}>{t(stage === offer.earlier ? 'settings.lock_screen.shows_earlier' : 'settings.lock_screen.shows', {label: stage.label})}{stage.arrival && ` ${t('settings.lock_screen.shows_arrival')}`}</p>)}
          </div>
          <Button variant={offer.enabled ? 'secondary' : 'primary'} loading={busy === offer.id} disabled={busy !== null && busy !== offer.id} aria-label={t.accessibleName(offer.enabled ? 'settings.lock_screen.turn_off_named' : 'settings.lock_screen.turn_on_named', {setting: offer.setting})} onClick={() => void turn(offer, !offer.enabled)}>{offer.enabled ? t('settings.lock_screen.turn_off') : t('settings.lock_screen.turn_on')}</Button>
        </li>)}
      </ul>
      <p className="activity-settings__note">{t('settings.lock_screen.private')}</p>
      <p className="activity-settings__note">{t('settings.lock_screen.limit')}</p>
      <p className="activity-settings__note">{t('settings.lock_screen.yours')}</p>
    </section>
  </div>;
}
