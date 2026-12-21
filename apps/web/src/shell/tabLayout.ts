import {activeAppItem, type ShellApp} from './apps';
import {activeContributionFor} from './navigation';
import type {NavigationContribution} from './types';

/**
 * The phone tab bar's areas and their order (pure logic). The areas are the
 * shell's own home, then the current app's items or, without apps, the
 * workspace's navigation, exactly as the host contributed them: the bar
 * never names a feature of its own.
 */

/** The route of the More tab's page. */
export const moreRoute = '/more';

/** The id of the home area; contributed ids never start with `shell:`. */
export const homeTabId = 'shell:home';

/** How many areas the bar holds before More takes the last slot. */
export const maxTabs = 4;

/** One area the bar or More can open: inert text and a route from the host. */
export type TabArea = {id: string; label: string; route: string; icon?: string};

/** What the bar shows: its areas in order, and the rest for More. `more` is false when every area fits. */
export type TabLayout = {tabs: TabArea[]; rest: TabArea[]; more: boolean};

/**
 * The bar's areas in order and the rest. When every area fits in the bar's
 * five slots, all are shown and there is no More. Otherwise the bar holds the
 * stored choice, its ids that no longer exist left out, topped up with the
 * default order up to four; More lists the others in the default order.
 */
export function tabLayout(areas: readonly TabArea[], stored?: readonly string[]): TabLayout {
  const byId = new Map(areas.map(area => [area.id, area]));
  const chosen: TabArea[] = [];
  for (const id of stored ?? []) {
    const area = byId.get(id);
    if (area && !chosen.includes(area)) chosen.push(area);
  }
  if (areas.length <= maxTabs + 1) {
    // Everything fits: the stored order first, then any area it lacks.
    return {tabs: [...chosen, ...areas.filter(area => !chosen.includes(area))], rest: [], more: false};
  }
  const tabs = chosen.slice(0, maxTabs);
  for (const area of areas) {
    if (tabs.length >= maxTabs) break;
    if (!tabs.includes(area)) tabs.push(area);
  }
  return {tabs, rest: areas.filter(area => !tabs.includes(area)), more: true};
}

/** Moves the id at `from` to `to` in a copy of `ids`; out-of-range indices change nothing. */
export function moveTab(ids: readonly string[], from: number, to: number): string[] {
  const next = [...ids];
  if (from < 0 || from >= next.length || to < 0 || to >= next.length || from === to) return next;
  const [id] = next.splice(from, 1);
  if (id !== undefined) next.splice(to, 0, id);
  return next;
}

/** Puts `id` in the bar in place of its last area, which goes to More. */
export function swapInTab(ids: readonly string[], id: string): string[] {
  if (ids.includes(id)) return [...ids];
  if (ids.length < maxTabs) return [...ids, id];
  return [...ids.slice(0, -1), id];
}

/**
 * The areas for the bar: home first, then each item with the icon its
 * feature contributed where the navigation names the same page, so an app's
 * item shows its object's glyph rather than a generic one.
 */
export function tabAreas(home: TabArea | undefined, items: readonly NavigationContribution[], navigation: readonly NavigationContribution[]): TabArea[] {
  const pathOf = (route: string) => route.split('?')[0] ?? route;
  const areas = items.map(item => {
    const feature = navigation.find(entry => pathOf(entry.route) === pathOf(item.route));
    const icon = feature?.icon && feature.icon !== 'cube' ? feature.icon : item.icon;
    return {id: item.id, label: item.label, route: item.route, ...(icon ? {icon} : {})};
  });
  return home ? [home, ...areas] : areas;
}

/** The id of the area the route shows, as the rail marks it; More for its own page. */
export function activeTabId(app: ShellApp | undefined, navigation: readonly NavigationContribution[], route: string, search = ''): string | undefined {
  if (route === '/') return homeTabId;
  if (route === moreRoute) return undefined;
  if (app && !app.allFeatures) return activeAppItem(app, route, search)?.id;
  return activeContributionFor(navigation, route)?.id;
}

/** Where this device keeps the bar's order: per workspace, and per app when the workspace has apps. */
export type TabScope = {workspaceId: string; appId?: string};

export function tabPreferenceKey(scope: TabScope): string {
  return `limiara.tabs.${[scope.workspaceId, scope.appId ?? ''].map(encodeURIComponent).join('.')}`;
}

/** The stored order; a convenience, so any storage failure or unreadable value means none. */
export function readTabChoice(scope: TabScope): string[] | undefined {
  try {
    const raw = window.localStorage.getItem(tabPreferenceKey(scope));
    if (raw === null) return undefined;
    const value: unknown = JSON.parse(raw);
    return Array.isArray(value) ? value.filter((id): id is string => typeof id === 'string') : undefined;
  } catch {
    return undefined;
  }
}

/** Keeps the order; `undefined` forgets it. Returns whether it was kept. */
export function writeTabChoice(scope: TabScope, ids: readonly string[] | undefined): boolean {
  try {
    const key = tabPreferenceKey(scope);
    if (ids === undefined) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify(ids));
    return true;
  } catch {
    return false;
  }
}
