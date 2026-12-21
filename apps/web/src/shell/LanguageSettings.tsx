import {useEffect, useId, type ReactNode, type RefObject} from 'react';
import {inDeviceShell} from '../device/session';
import {Alert, Button} from '../components/ui';
import {ownName, previewLanguages, quote, selectableLanguages, useLanguage, useT} from '../i18n';

export const languageSettingsRoute = '/settings/language';

/**
 * Settings → Language (ADR 0042 §2): the system language, named with the
 * language it currently gives, then each shipped language by its own
 * name, a preview marked as one. A choice applies at once, without a reload, and is kept for this
 * browser or device only. While the chosen language's messages load, the
 * page says so; if they cannot be loaded, the app stays in the language it
 * shows, and the page says that and offers to try again.
 */
export function LanguageSettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const {choice, systemLanguage, language, setChoice, pending, retry} = useLanguage();
  const named = (tag: string) => quote(<span lang={tag}>{ownName(tag)}</span>);
  const name = useId();
  const descriptionId = `${name}-description`;
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.language.title')}); }, [t]);
  const options: {value: string; label: ReactNode; lang?: string}[] = [
    {value: '', label: t.rich('settings.language.system', {language: quote(<span lang={systemLanguage}>{ownName(systemLanguage)}</span>)})},
    // A preview (ADR 0042 §10) says so in the language the page is in.
    ...selectableLanguages.map(tag => previewLanguages.includes(tag)
      ? {value: tag, label: t.rich('settings.language.preview', {language: <span lang={tag}>{ownName(tag)}</span>})}
      : {value: tag, label: ownName(tag), lang: tag}),
  ];
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.language.title')}</h1>
      <p id={descriptionId}>{t('settings.language.intro')}</p>
    </div></header>
    <form className="language-settings" onSubmit={event => event.preventDefault()}>
      <fieldset aria-describedby={descriptionId}>
        <legend>{t('settings.language.legend')}</legend>
        {options.map(option => {
          const id = `${name}-${option.value || 'system'}`;
          return <div className="language-settings__option" key={option.value || 'system'}>
            <input type="radio" id={id} name={name} value={option.value} checked={(choice ?? '') === option.value} onChange={() => setChoice(option.value || null)} />
            <label htmlFor={id} lang={option.lang}>{option.label}</label>
          </div>;
        })}
      </fieldset>
      <p className="language-settings__note" role="status" aria-live="polite">
        {pending && !pending.failed
          ? <span className="language-settings__loading">{t.rich('settings.language.loading', {language: named(pending.language)})}</span>
          : t.rich('settings.language.current', {language: named(language)})}
      </p>
      {pending?.failed && <Alert variant="danger" title={t('settings.language.failed_title')}>
        <p>{t.rich('settings.language.failed', {language: named(pending.language), current: named(language)})}</p>
        <Button size="small" variant="secondary" onClick={retry}>{t('common.try_again')}</Button>
      </Alert>}
      <p className="language-settings__note">{inDeviceShell() ? t('settings.language.device_note') : t('settings.language.browser_note')}</p>
    </form>
  </div>;
}
