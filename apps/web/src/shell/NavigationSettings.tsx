import {useContext, useEffect, useId, useState, type RefObject} from 'react';
import {Alert, Skeleton} from '../components/ui';
import {DeviceMapContext} from '../device/mapContext';
import {NavigationContext, readNavigationApp, writeNavigationApp, type NavigationApp} from '../device/navigation';
import {useT} from '../i18n';
import {NavigationAppChoice} from '../objects/Directions';
import {AddressLookupContext} from '../workspace/AddressFinder';
import {addressLookupProviders} from '../workspace/addressLookup';
import '../workspace/addToContacts.css';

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

/** The member's yes to the phone sending where it is for a route: `null` where it draws no map, undefined while it loads. */
export function useWaysAllowed(): [boolean | null | undefined, (allowed: boolean | null) => void] {
  const client = useContext(DeviceMapContext);
  const [allowed, setAllowed] = useState<boolean | null>();
  useEffect(() => {
    if (!client) { setAllowed(null); return; }
    const controller = new AbortController();
    void client.waysAllowed(controller.signal).then(next => { if (!controller.signal.aborted) setAllowed(next); });
    return () => controller.abort();
  }, [client]);
  return [allowed, setAllowed];
}

/**
 * Settings → Navigation app (ADR 0041 §3): which maps app gives the member
 * directions on this phone, and their yes to routes from where they are,
 * which they take back here (§10). Kept on the phone, at once.
 */
export function NavigationSettingsPage({onNavigate, headingRef}: {onNavigate: (route: string) => void; headingRef?: RefObject<HTMLHeadingElement | null>}) {
  const t = useT();
  const apps = useNavigationApps();
  const [chosen, setChosen] = useState(readNavigationApp);
  const [kept, setKept] = useState<boolean | 'for_now' | null>(null);
  const map = useContext(DeviceMapContext);
  const [ways, setWays] = useWaysAllowed();
  const [saving, setSaving] = useState(false);
  const helpId = useId();
  const company = addressLookupProviders[useContext(AddressLookupContext)?.platform ?? 'ios']?.company ?? '';
  const allow = async (allowed: boolean) => {
    if (!map || saving) return;
    setSaving(true);
    setKept(null);
    try {
      await map.allowWays(allowed);
      setWays(allowed);
      setKept(true);
    } catch {
      // A no counts at once in the shell, kept or not.
      const now = await map.waysAllowed();
      setKept(!allowed && now === false ? 'for_now' : false);
      setWays(now);
    } finally {
      setSaving(false);
    }
  };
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
    {typeof ways === 'boolean' && <div className="add-to-contacts-settings navigation-ways" aria-busy={saving || undefined}>
      <label className="add-to-contacts-settings__switch">
        <input type="checkbox" role="switch" checked={ways} disabled={saving} aria-describedby={helpId} onChange={event => { void allow(event.target.checked); }} />
        <span>{t('navigation.ways.label')}</span>
      </label>
      <p id={helpId} className="add-to-contacts-settings__help">{t('navigation.ways.help', {company})}</p>
    </div>}
    <div role="status">{kept === true && <p>{t('navigation.settings.kept')}</p>}{(kept === false || kept === 'for_now') && <Alert variant="warning" title={t('navigation.settings.not_kept')}>{kept === 'for_now' && t('navigation.ways.for_now')}</Alert>}</div>
  </div>;
}
