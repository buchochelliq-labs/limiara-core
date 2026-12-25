import {useContext, useEffect, useState, type RefObject} from 'react';
import {Alert, Skeleton} from '../components/ui';
import {NavigationContext, readNavigationApp, writeNavigationApp, type NavigationApp} from '../device/navigation';
import {useT} from '../i18n';
import {NavigationAppChoice} from '../objects/Directions';

export const navigationSettingsRoute = '/settings/navigation';

/** The phone's directions apps, for the settings list and page: undefined while they load. */
export function useNavigationApps(): NavigationApp[] | undefined {
  const client = useContext(NavigationContext);
  const [apps, setApps] = useState<NavigationApp[]>();
  useEffect(() => {
    if (!client) { setApps([]); return; }
    const controller = new AbortController();
    void client.apps(controller.signal).then(next => { if (!controller.signal.aborted) setApps(next); });
    return () => controller.abort();
  }, [client]);
  return apps;
}

/**
 * Settings → Navigation app (ADR 0041 §3): which maps app gives the member
 * directions on this phone. Kept on the phone, at once.
 */
export function NavigationSettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const apps = useNavigationApps();
  const [chosen, setChosen] = useState(readNavigationApp);
  const [kept, setKept] = useState<boolean | null>(null);
  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.navigation.title')}); }, [t]);
  return <div className="content-canvas">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.navigation.title')}</h1>
      <p>{t('navigation.settings.intro')}</p>
    </div></header>
    {!apps ? <Skeleton label={t('navigation.settings.loading')} lines={3} />
      : apps.length === 0 ? <Alert variant="info" title={t('navigation.settings.unavailable')} />
        : <NavigationAppChoice apps={apps} value={chosen && apps.includes(chosen) ? chosen : null} ask onChange={app => { setChosen(app); setKept(writeNavigationApp(app)); }} />}
    <div role="status">{kept === true && <p>{t('navigation.settings.kept')}</p>}{kept === false && <Alert variant="warning" title={t('navigation.settings.not_kept')} />}</div>
  </div>;
}
