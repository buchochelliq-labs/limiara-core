import {useEffect, type RefObject} from 'react';
import brandMark from '../assets/limiara-mark.svg';
import {useT} from '../i18n';

export const aboutRoute = '/settings/about';

/** When development started: July 2026. Mid-month, so every time zone shows July. */
const STARTED = new Date('2026-07-15T12:00:00Z');

/**
 * Settings → About: why the app was made and who it is for, the story of its
 * name and mark, and where it has come from. "Love" is always shown as a
 * purple heart, named "love" for screen readers.
 */
export function AboutPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.about.title')}); }, [t]);
  const heart = <span className="about__heart" role="img" aria-label={t('about.love')}>💜</span>;
  const brand = t('shell.brand');
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.about.heading', {brand})}</h1>
    </div></header>
    <article className="about">
      <img className="about__mark" src={brandMark} alt={t('about.mark_alt')} width={96} height={96} />
      <p className="about__lead">{t.rich('about.why', {heart, brand})}</p>
      <section aria-labelledby="about-name">
        <h2 id="about-name">{t('about.name.title')}</h2>
        <p>{t('about.name', {brand})}</p>
      </section>
      <section aria-labelledby="about-history">
        <h2 id="about-history">{t('about.history.title')}</h2>
        <p>{t('about.history', {started: STARTED, brand})}</p>
      </section>
      <p className="about__maker">{t('about.made_by')}</p>
      <p className="about__tagline">{t.rich('about.tagline', {heart})}</p>
    </article>
  </div>;
}
