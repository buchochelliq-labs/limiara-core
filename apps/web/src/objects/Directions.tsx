import React, {createContext, useCallback, useContext, useEffect, useId, useMemo, useRef, useState} from 'react';
import {createPortal} from 'react-dom';
import {NavigationArrow} from '@phosphor-icons/react';
import {Button, Modal} from '../components/ui';
import {NavigationContext, readNavigationApp, writeNavigationApp, type NavigationApp, type NavigationTarget} from '../device/navigation';
import {useT} from '../i18n';
import {directionsTarget, mapsDirectionsUrl} from './address';
import './directions.css';

/**
 * Directions to an address, wherever the app offers them (ADR 0041 §3). On
 * a phone that opens them itself, a press goes to the member's own maps
 * app; everywhere else the link is followed as any link.
 */
export type Directions = {
  /** Whether this phone opens directions itself. */
  here: boolean;
  /** Takes over a press on a directions link; does nothing where the link is to be followed. */
  follow(event: React.MouseEvent, address: unknown): void;
  /** Opens directions to `address`. */
  start(address: unknown): void;
};

const DirectionsContext = createContext<Directions>({here: false, follow: () => undefined, start: () => undefined});

export const useDirections = (): Directions => useContext(DirectionsContext);

/** The way to an address in the member's maps: a link, which a phone that opens directions itself takes over. */
export function DirectionsLink({address, label, className}: {address: unknown; label: string; className: string}) {
  const t = useT();
  const directions = useDirections();
  const newTabId = useId();
  const href = mapsDirectionsUrl(address);
  if (!href) return null;
  return <>
    <a className={className} href={href} target="_blank" rel="noopener noreferrer" aria-describedby={directions.here ? undefined : newTabId} onClick={event => directions.follow(event, address)}><span><NavigationArrow aria-hidden="true" weight="fill" />{label}</span></a>
    {!directions.here && <span id={newTabId} hidden>{t('today.card.new_tab')}</span>}
  </>;
}

type Asking = {to: NavigationTarget; apps: NavigationApp[]; chosen: NavigationApp; failed: NavigationApp | null; busy: boolean};

/** Holds the one question which app to use, over whatever page asked. */
export function DirectionsProvider({children}: {children: React.ReactNode}) {
  const t = useT();
  const client = useContext(NavigationContext);
  const [here, setHere] = useState(false);
  const [asking, setAsking] = useState<Asking | null>(null);
  /** The apps last read: what is offered when they cannot be read again. */
  const seen = useRef<NavigationApp[]>([]);
  useEffect(() => {
    setHere(false);
    if (!client) return;
    const controller = new AbortController();
    let found = false;
    const read = () => { void client.apps(controller.signal).then(apps => { if (!controller.signal.aborted && apps.length > 0) { found = true; seen.current = apps; setHere(true); } }); };
    read();
    // None, or no answer: asked again once the app is back in front.
    const onShown = () => { if (!found && document.visibilityState === 'visible') read(); };
    document.addEventListener('visibilitychange', onShown);
    return () => { controller.abort(); document.removeEventListener('visibilitychange', onShown); };
  }, [client]);

  const starting = useRef(false);
  const start = useCallback((address: unknown) => {
    const to = directionsTarget(address);
    // A second tap while the first is on its way opens nothing more.
    if (!client || !to || starting.current) return;
    starting.current = true;
    void (async () => {
      // Read at each press: an app may have been removed since.
      const found = await client.apps();
      const apps = found.length > 0 ? found : seen.current;
      const kept = readNavigationApp();
      const app = apps.find(one => one.id === kept) ?? (apps.length === 1 ? apps[0] : undefined);
      const failed = app && !await client.open(app.id, to) ? app : null;
      if (app && !failed) return;
      const chosen = app ?? apps[0];
      if (chosen) setAsking({to, apps, chosen, failed, busy: false});
    })().finally(() => { starting.current = false; });
  }, [client]);
  const value = useMemo<Directions>(() => ({
    here,
    start,
    follow: (event, address) => {
      if (!here) return;
      event.preventDefault();
      start(address);
    },
  }), [here, start]);

  const open = async () => {
    if (!client || !asking || asking.busy) return;
    const {chosen, to} = asking;
    setAsking({...asking, busy: true});
    if (await client.open(chosen.id, to)) {
      writeNavigationApp(chosen.id);
      setAsking(null);
    } else {
      setAsking({...asking, failed: chosen, busy: false});
    }
  };
  return <DirectionsContext.Provider value={value}>
    {children}
    {asking && createPortal(<Modal title={t('navigation.with')} onClose={() => setAsking(null)} busy={asking.busy}>
      <form className="navigation-choice" onSubmit={event => { event.preventDefault(); void open(); }}>
        {asking.failed && <p role="alert">{t('navigation.failed', {app: asking.failed.name})}</p>}
        <NavigationAppChoice apps={asking.apps} value={asking.chosen} onChange={chosen => setAsking({...asking, chosen: chosen ?? asking.chosen})} />
        <p className="navigation-choice__note">{t('navigation.note')}</p>
        <Button type="submit" aria-busy={asking.busy || undefined}>{t('navigation.open', {app: asking.chosen.name})}</Button>
      </form>
    </Modal>, document.body)}
  </DirectionsContext.Provider>;
}

/** The phone's directions apps, one of them chosen; with `ask`, also none: the member is asked the next time. */
export function NavigationAppChoice({apps, value, ask, onChange}: {apps: readonly NavigationApp[]; value: NavigationApp | null; ask?: boolean; onChange: (app: NavigationApp | null) => void}) {
  const t = useT();
  const row = (app: NavigationApp | null, label: string) => <label key={app?.id ?? ''} className="navigation-choice__app">
    <input type="radio" name="navigation-app" checked={value?.id === app?.id} onChange={() => onChange(app)} />
    <span>{label}</span>
  </label>;
  return <fieldset className="navigation-choice__apps">
    <legend className="sr-only">{t('navigation.with')}</legend>
    {apps.map(app => row(app, app.name))}
    {ask && row(null, t('navigation.ask'))}
  </fieldset>;
}
