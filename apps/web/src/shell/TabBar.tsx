import React, {useCallback, useEffect, useMemo, useState} from 'react';
import {DotsThree, House} from '@phosphor-icons/react';
import {useT} from '../i18n';
import {ObjectGlyph} from './ObjectIcon';
import {activeTabId, homeTabId, moreRoute, readTabChoice, tabAreas, tabLayout, writeTabChoice, type TabArea, type TabLayout, type TabScope} from './tabLayout';
import type {ShellApp} from './apps';
import type {NavigationContribution} from './types';
import './tab-bar.css';

/** The glyph of an area: the shell's house for home, the feature's own token otherwise. */
export function TabGlyph({area, active = false}: {area: TabArea; active?: boolean}) {
  if (area.id === homeTabId) return <House aria-hidden="true" weight={active ? 'fill' : 'regular'} />;
  return <ObjectGlyph icon={area.icon} weight={active ? 'fill' : 'regular'} />;
}

export type TabBarState = {
  areas: TabArea[];
  layout: TabLayout;
  /** Keeps the order of the bar's areas on this device; returns whether it was kept. */
  save: (ids: readonly string[]) => boolean;
};

/**
 * The bar's areas for the current app or, without apps, the workspace's
 * navigation, and this device's order for them (kept per workspace and app).
 */
export function useTabBar({workspaceId, app, items, navigation, homeLabel}: {workspaceId: string; app: ShellApp | undefined; items: readonly NavigationContribution[]; navigation: readonly NavigationContribution[]; homeLabel: string}): TabBarState {
  const scope = useMemo<TabScope>(() => ({workspaceId, ...(app && !app.allFeatures ? {appId: app.id} : {})}), [workspaceId, app]);
  const [stored, setStored] = useState<string[] | undefined>(() => readTabChoice(scope));
  useEffect(() => { setStored(readTabChoice(scope)); }, [scope]);
  const areas = useMemo(() => tabAreas({id: homeTabId, label: homeLabel, route: '/'}, items, navigation), [homeLabel, items, navigation]);
  const layout = useMemo(() => tabLayout(areas, stored), [areas, stored]);
  const save = useCallback((ids: readonly string[]) => {
    const kept = writeTabChoice(scope, ids);
    setStored([...ids]);
    return kept;
  }, [scope]);
  return {areas, layout, save};
}

/** Whether a name is of several words and longer than a fifth of a phone's width holds: the bar then has room for two lines. */
const twoLines = (label: string) => label.length > 12 && /\s/.test(label.trim());

/**
 * The phone's bottom tab bar: the bar's areas, then More when some area is
 * left over. Shown on the compact layout only; the menu keeps the workspace,
 * apps and settings.
 */
export function TabBar({layout, app, navigation, route, search = '', onNavigate}: {layout: TabLayout; app: ShellApp | undefined; navigation: readonly NavigationContribution[]; route: string; search?: string; onNavigate: (route: string) => void}) {
  const t = useT();
  const activeId = activeTabId(app, navigation, route, search);
  const restIds = new Set(layout.rest.map(area => area.id));
  // A page of an area in More, or More itself, marks the More tab.
  const moreActive = route === moreRoute || (activeId !== undefined && restIds.has(activeId));
  const open = (event: React.MouseEvent, next: string) => { event.preventDefault(); onNavigate(next); };
  return <nav className="tab-bar density-fixed" data-two-lines={layout.tabs.some(area => twoLines(area.label)) || undefined} aria-label={t('shell.tabs.label')}>
    <ul>
      {layout.tabs.map(area => {
        const active = activeId === area.id;
        return <li key={area.id}>
          <a href={area.route} className="tab-bar__tab" data-tab={area.id} aria-current={active ? 'page' : undefined} onClick={event => open(event, area.route)}>
            <span className="tab-bar__icon"><TabGlyph area={area} active={active} /></span>
            <span className="tab-bar__label">{area.label}</span>
          </a>
        </li>;
      })}
      {layout.more && <li>
        <a href={moreRoute} className="tab-bar__tab" data-tab="more" aria-current={moreActive ? 'page' : undefined} onClick={event => open(event, moreRoute)}>
          <span className="tab-bar__icon"><DotsThree aria-hidden="true" weight="bold" /></span>
          <span className="tab-bar__label">{t('shell.tabs.more')}</span>
        </a>
      </li>}
    </ul>
  </nav>;
}
