import {useEffect, useId, useState, type RefObject} from 'react';
import {Alert} from '../components/ui';
import {inDeviceShell} from '../device/session';
import {useT} from '../i18n';
import type {ShellApp} from './apps';
import {useAppText} from './AppSwitcher';

export const openingAppSettingsRoute = '/settings/opening-app';

/** What Settings → Open the app in needs; the shell owns the choice and its storage. */
export type OpeningApp = {
  /** The apps the member can use, in the host's order: the first is the default. */
  apps: readonly ShellApp[];
  /** The app that opens now. */
  opens: ShellApp;
  /** Keeps the choice; returns whether it was kept. */
  onChoose: (app: ShellApp) => boolean;
};

/**
 * Settings → Open the app in (ADR 0041 §6): one choice among the apps the
 * member can use, with the one that opens for a member who has chosen none
 * marked. It is the app menu's choice, shown as one: both of the menu's are
 * kept here, on this browser or device, so choosing replaces either.
 */
export function OpeningAppSettingsPage({opening, onNavigate, headingRef}: {opening?: OpeningApp; onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const text = useAppText();
  const name = useId();
  const descriptionId = `${name}-description`;
  const [result, setResult] = useState<'kept' | 'refused' | undefined>();
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.opening_app.title')}); }, [t]);
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.opening_app.title')}</h1>
      <p id={descriptionId}>{opening ? t('settings.opening_app.intro') : t('settings.opening_app.only_one')}</p>
    </div></header>
    {opening && <form className="appearance-settings" onSubmit={event => event.preventDefault()}>
      <fieldset aria-describedby={descriptionId}>
        <legend>{t('settings.opening_app.legend')}</legend>
        {opening.apps.map((app, index) => {
          const id = `${name}-${index}`;
          return <div className="appearance__option" key={app.id}>
            <input type="radio" id={id} name="opening-app" value={app.id} checked={app.id === opening.opens.id} onChange={() => setResult(opening.onChoose(app) ? 'kept' : 'refused')} />
            <label htmlFor={id}><span className="appearance__text">
              <span className="appearance__name">{text.label(app)}</span>
              {index === 0 && <>{' '}<span className="appearance__note">{t('settings.opening_app.default')}</span></>}
            </span></label>
          </div>;
        })}
      </fieldset>
      <p className="appearance__saved" role="status">{result === 'kept' ? t('settings.opening_app.kept', {app: text.label(opening.opens)}) : ''}</p>
      {result === 'refused' && <Alert variant="danger" role="alert" title={t('settings.opening_app.refused_title')}>{t('settings.opening_app.refused', {app: text.label(opening.opens)})}</Alert>}
      <p className="appearance__note-line">{inDeviceShell() ? t('settings.opening_app.device_note') : t('settings.opening_app.browser_note')}</p>
    </form>}
  </div>;
}
