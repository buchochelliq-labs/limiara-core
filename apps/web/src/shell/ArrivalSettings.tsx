import {useCallback, useContext, useEffect, useId, useState, type RefObject} from 'react';
import {Alert, Button, Select, Skeleton} from '../components/ui';
import {ArrivalError, arrivalChangedEvent, type ArrivalFailure, type ArrivalState} from '../device/arrival';
import {ArrivalContext} from '../device/arrivalContext';
import {useLanguage, useT} from '../i18n';
import {useExplanationFocus} from './useExplanationFocus';
import {addressLookupProviders} from '../workspace/addressLookup';

export const arrivalSettingsRoute = '/settings/arrival';

/** The distances offered, within what the phone allows. */
const radii = [50, 100, 150, 200, 250, 300, 400, 500];

/** The setting's state, for the settings list: undefined while it loads. */
export function useArrivalState(): ArrivalState | undefined {
  const client = useContext(ArrivalContext);
  const [state, setState] = useState<ArrivalState>();
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    void client.state(controller.signal).then(next => { if (!controller.signal.aborted) setState(next); });
    return () => controller.abort();
  }, [client]);
  return state;
}

/**
 * Settings → Ask when I arrive (ADR 0041 §13): the member's own switch on
 * this phone, off until they turn it on. Turning it on explains first
 * what the phone does and that the position stays on it, and only then
 * lets the phone ask for the permission. Nobody else can turn it on.
 */
export function ArrivalSettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const client = useContext(ArrivalContext);
  const {language} = useLanguage();
  const [state, setState] = useState<ArrivalState>();
  const [explaining, setExplaining] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<ArrivalFailure | null>(null);
  const explainId = useId();
  const explanation = useExplanationFocus(explaining);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.arrival.title')}); }, [t]);
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    void client.state(controller.signal).then(next => { if (!controller.signal.aborted) setState(next); });
    return () => controller.abort();
  }, [client]);
  const change = useCallback(async (next: {enabled?: boolean; radiusM?: number}) => {
    if (!client) return;
    setBusy(true);
    setFailed(null);
    try {
      setState(await client.change({...next, language}));
      setExplaining(false);
      window.dispatchEvent(new Event(arrivalChangedEvent));
    } catch (error) {
      setFailed(error instanceof ArrivalError ? error.reason : 'failed');
      if (error instanceof ArrivalError && error.reason === 'denied') setExplaining(false);
    } finally {
      setBusy(false);
    }
  }, [client, language]);
  const header = <header className="page-header"><div>
    <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
    <h1 ref={headingRef} tabIndex={-1}>{t('settings.arrival.title')}</h1>
    <p>{t('settings.arrival.intro')}</p>
  </div></header>;
  if (!client || state?.available === false) return <div className="content-canvas">{header}<p className="arrival-settings__note">{t('settings.arrival.unavailable')}</p></div>;
  if (!state) return <div className="content-canvas">{header}<Skeleton label={t('settings.arrival.loading')} lines={3} /></div>;
  if (!state.offered && !state.enabled) return <div className="content-canvas">{header}<p className="arrival-settings__note">{t('settings.arrival.not_offered')}</p></div>;
  return <div className="content-canvas">
    {header}
    <section className="arrival-settings" aria-busy={busy || undefined}>
      <p className="arrival-settings__state" role="status" aria-live="polite">
        <strong>{state.enabled ? t('settings.arrival.on') : t('settings.arrival.off')}</strong>
        {state.enabled && <span>{t('settings.arrival.watched', {count: state.watched})}</span>}
      </p>
      {failed === 'denied' && <Alert variant="warning" title={t('settings.arrival.denied_title')}>{t('settings.arrival.denied')}</Alert>}
      {failed !== null && failed !== 'denied' && <Alert variant="danger" title={t('settings.arrival.failed_title')}>{t('settings.arrival.failed')}</Alert>}
      {!state.enabled && !explaining && <div className="arrival-settings__actions">
        <Button ref={explanation.switchRef} onClick={() => { setFailed(null); setExplaining(true); }}>{t('settings.arrival.turn_on')}</Button>
      </div>}
      {!state.enabled && explaining && <section className="arrival-settings__explain" aria-labelledby={explainId}>
        <h2 id={explainId} ref={explanation.headingRef} tabIndex={-1}>{t('settings.arrival.explain.title')}</h2>
        <ul>
          <li>{t('settings.arrival.explain.position')}</li>
          <li>{t('settings.arrival.explain.circles')}</li>
          <li>{t('settings.arrival.explain.lookup', {company: addressLookupProviders.ios?.company ?? ''})}</li>
          <li>{t('settings.arrival.explain.lock_screen')}</li>
          <li>{t('settings.arrival.explain.permission')}</li>
        </ul>
        <div className="arrival-settings__actions">
          <Button loading={busy} onClick={() => void change({enabled: true})}>{t('settings.arrival.explain.continue')}</Button>
          <Button variant="secondary" disabled={busy} onClick={() => setExplaining(false)}>{t('common.cancel')}</Button>
        </div>
      </section>}
      {state.enabled && <>
        {state.location === 'when_in_use' && <Alert variant="info" title={t('settings.arrival.when_in_use_title')}>{t('settings.arrival.when_in_use')}</Alert>}
        {state.location === 'denied' && <Alert variant="warning" title={t('settings.arrival.denied_title')}>{t('settings.arrival.denied')}</Alert>}
        {state.notifications === false && <Alert variant="info" title={t('settings.arrival.notifications_off_title')}>{t('settings.arrival.notifications_off')}</Alert>}
        <form onSubmit={event => event.preventDefault()}>
          <Select label={t('settings.arrival.radius.label')} description={t('settings.arrival.radius.help')} value={String(state.radiusM)} disabled={busy} onChange={event => void change({radiusM: Number(event.target.value)})}>
            {[...new Set([...radii, state.radiusM])].filter(metres => metres >= state.radiusMinM && metres <= state.radiusMaxM).sort((a, b) => a - b).map(metres => <option key={metres} value={metres}>{t('settings.arrival.radius.option', {metres})}</option>)}
          </Select>
        </form>
        <div className="arrival-settings__actions">
          <Button ref={explanation.switchRef} variant="secondary" loading={busy} onClick={() => void change({enabled: false})}>{t('settings.arrival.turn_off')}</Button>
        </div>
      </>}
      <p className="arrival-settings__note">{t('settings.arrival.yours')}</p>
    </section>
  </div>;
}
