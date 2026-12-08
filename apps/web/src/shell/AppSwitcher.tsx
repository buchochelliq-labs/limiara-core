import React, {useEffect, useRef, useState} from 'react';
import {CaretDown} from '@phosphor-icons/react';
import {ObjectTile} from './ObjectIcon';
import type {ShellApp} from './apps';
import {quote, useT} from '../i18n';

/** What the switcher needs to know and do; the shell owns the choices and their storage. */
export type AppSwitcherProps = {
  apps: readonly ShellApp[];
  current: ShellApp;
  /** The app "Your default" marks: the member's own default, else the first app. */
  memberDefault?: string;
  /** This device's choice, when one is kept. */
  deviceChoice?: string;
  onChoose: (app: ShellApp) => void;
  onMakeDefault: (app: ShellApp, scope: 'member' | 'device') => void;
};

/** An app's name and description in the member's language: "All features" is the shell's own. */
export function useAppText() {
  const t = useT();
  return {
    label: (app: ShellApp) => (app.allFeatures ? t('shell.apps.all_features') : app.label),
    description: (app: ShellApp) => (app.allFeatures ? t('shell.apps.all_features_description') : app.description),
  };
}

/**
 * The app whose default the footer offers: the one in focus, or the current
 * one, unless that is already the default; then the first other app.
 */
function defaultTarget(apps: readonly ShellApp[], current: ShellApp, memberDefault: string | undefined, focused: string | undefined): ShellApp | undefined {
  const candidate = apps.find(app => app.id === focused) ?? current;
  return candidate.id !== memberDefault ? candidate : apps.find(app => app.id !== memberDefault);
}

function AppRow({app, current, memberDefault, deviceChoice, role, onChoose, onFocus, tabIndex}: {app: ShellApp; current: boolean; memberDefault?: string; deviceChoice?: string; role?: 'menuitemradio'; onChoose: () => void; onFocus?: () => void; tabIndex?: number}) {
  const t = useT();
  const text = useAppText();
  const description = text.description(app);
  return <button type="button" className="app-switcher__app" data-app={app.id} role={role} aria-checked={role ? current : undefined} aria-current={role ? undefined : current || undefined} tabIndex={tabIndex} onClick={onChoose} onFocus={onFocus} onMouseEnter={onFocus}>
    <ObjectTile item={app} />
    <span className="app-switcher__app-text">
      <strong>{text.label(app)}</strong>
      {description && <span>{description}</span>}
    </span>
    <span className="app-switcher__tags">
      {current && <span className="app-switcher__tag">{t('shell.apps.current')}</span>}
      {memberDefault === app.id && <span className="app-switcher__tag">{t('shell.apps.your_default')}</span>}
      {deviceChoice === app.id && deviceChoice !== memberDefault && <span className="app-switcher__tag">{t('shell.apps.this_device')}</span>}
    </span>
  </button>;
}

function DefaultActions({target, memberDefault, deviceChoice, onMakeDefault, menu = false}: {target: ShellApp | undefined; memberDefault?: string; deviceChoice?: string; onMakeDefault: AppSwitcherProps['onMakeDefault']; menu?: boolean}) {
  const t = useT();
  const text = useAppText();
  if (!target) return null;
  const member = target.id !== memberDefault;
  const device = target.id !== deviceChoice;
  if (!member && !device) return null;
  const role = menu ? 'menuitem' : undefined;
  return <div className="app-switcher__defaults">
    {member && <button type="button" role={role} tabIndex={menu ? -1 : undefined} className="app-switcher__make-default" onClick={() => onMakeDefault(target, 'member')}>{t.rich('shell.apps.make_default', {app: quote(text.label(target))})}</button>}
    {device && <button type="button" role={role} tabIndex={menu ? -1 : undefined} className="app-switcher__device-default" onClick={() => onMakeDefault(target, 'device')}>{t('shell.apps.device_only')}</button>}
  </div>;
}

/**
 * The app switcher beside the workspace name (ADR 0041 §6): a menu button
 * listing the apps the member can use, marking the current one and their
 * default, with "Make … my default" and "or only on this device". Arrow keys,
 * Home and End move between entries; Escape and Tab close it.
 */
export function AppSwitcher({apps, current, memberDefault, deviceChoice, onChoose, onMakeDefault}: AppSwitcherProps) {
  const t = useT();
  const text = useAppText();
  const [open, setOpen] = useState(false);
  const [focused, setFocused] = useState<string | undefined>();
  const buttonRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const entries = () => Array.from(menuRef.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? []);
  const close = (focusButton = true) => {
    setOpen(false);
    setFocused(undefined);
    if (focusButton) buttonRef.current?.focus();
  };

  useEffect(() => {
    if (!open) return;
    // The current app first, as a radio menu would.
    const items = entries();
    (items.find(item => item.getAttribute('aria-checked') === 'true') ?? items[0])?.focus();
    const onPointer = (event: MouseEvent) => {
      const target = event.target as Node;
      if (menuRef.current?.contains(target) || buttonRef.current?.contains(target)) return;
      setOpen(false);
      setFocused(undefined);
    };
    document.addEventListener('mousedown', onPointer);
    return () => document.removeEventListener('mousedown', onPointer);
  }, [open]);

  const onMenuKey = (event: React.KeyboardEvent) => {
    const items = entries();
    const index = items.indexOf(document.activeElement as HTMLElement);
    const move = (next: number) => {
      event.preventDefault();
      const item = items[(next + items.length) % items.length];
      item?.focus();
      // The footer's default follows the app in focus, and stays put while the footer has it.
      const app = item?.dataset.app;
      if (app) setFocused(app);
    };
    if (event.key === 'ArrowDown') move(index + 1);
    else if (event.key === 'ArrowUp') move(index - 1);
    else if (event.key === 'Home') move(0);
    else if (event.key === 'End') move(items.length - 1);
    else if (event.key === 'Escape') { event.preventDefault(); close(); }
    else if (event.key === 'Tab') close(false);
  };

  const onButtonKey = (event: React.KeyboardEvent) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); setOpen(true); }
  };

  const target = defaultTarget(apps, current, memberDefault, focused);
  return <div className="app-switcher">
    <button ref={buttonRef} type="button" className="app-switcher__button" aria-haspopup="menu" aria-expanded={open} aria-controls="app-switcher-menu" aria-label={t.accessibleName('shell.apps.switcher', {app: text.label(current)})} onClick={() => setOpen(value => !value)} onKeyDown={onButtonKey}>
      <ObjectTile item={current} size="small" />
      <span className="app-switcher__current">{text.label(current)}</span>
      <CaretDown aria-hidden="true" />
    </button>
    {open && <div ref={menuRef} id="app-switcher-menu" className="app-switcher__menu" role="menu" aria-label={t('shell.apps.heading')} onKeyDown={onMenuKey}>
      <p className="app-switcher__heading" aria-hidden="true">{t('shell.apps.heading')}</p>
      {apps.map(app => <AppRow key={app.id} app={app} role="menuitemradio" tabIndex={-1} current={app.id === current.id} memberDefault={memberDefault} deviceChoice={deviceChoice} onFocus={() => setFocused(app.id)} onChoose={() => { close(); onChoose(app); }} />)}
      {apps.length > 1 && <DefaultActions menu target={target} memberDefault={memberDefault} deviceChoice={deviceChoice} onMakeDefault={onMakeDefault} />}
    </div>}
  </div>;
}

/**
 * The switcher at the top of the phone's navigation drawer: the apps under an
 * "Apps" heading, as plain buttons in the drawer's tab order.
 */
export function DrawerApps({apps, current, memberDefault, deviceChoice, onChoose, onMakeDefault}: AppSwitcherProps) {
  const t = useT();
  return <section className="drawer-apps" aria-labelledby="drawer-apps-heading">
    <h2 id="drawer-apps-heading" className="drawer-apps__heading">{t('shell.apps.heading')}</h2>
    <ul className="drawer-apps__list">
      {apps.map(app => <li key={app.id}><AppRow app={app} current={app.id === current.id} memberDefault={memberDefault} deviceChoice={deviceChoice} onChoose={() => onChoose(app)} /></li>)}
    </ul>
    {apps.length > 1 && <DefaultActions target={current.id !== memberDefault ? current : undefined} memberDefault={memberDefault} deviceChoice={deviceChoice} onMakeDefault={onMakeDefault} />}
  </section>;
}
