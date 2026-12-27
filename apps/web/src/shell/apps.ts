import type {AppContribution, AppItemContribution, NavigationContribution} from './types';

/**
 * Apps in the shell (ADR 0041 §6): which app is current, which one opens on
 * start, and which one a deep link belongs to. Apps are presentational only:
 * the host has already left out every item the member cannot read, and the
 * shell never adds one.
 */

/** The id of the app the shell builds when the workspace's plugins declare none. */
export const allFeaturesAppId = 'all-features';

/** An app as the shell shows it: a contributed one, or "All features" built from the navigation. */
export type ShellApp = AppContribution & {allFeatures?: true};

function navigationItem(item: NavigationContribution): AppItemContribution {
  const object = item.route.match(/^\/o\/([^/?#]+)$/)?.[1];
  return {id: item.id, kind: 'object', label: item.label, route: item.route, ...(object ? {object: decodeSegment(object)} : {})};
}

function decodeSegment(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/**
 * The apps the switcher offers: the contributed ones, then "All features"
 * when some enabled feature is in none of them, so nothing the workspace has
 * becomes unreachable. Without contributed apps, "All features" alone, which
 * is the shell as it was before apps.
 */
export function shellApps(apps: readonly AppContribution[] | undefined, navigation: readonly NavigationContribution[]): ShellApp[] {
  const contributed: ShellApp[] = (apps ?? []).filter(app => app.items.length > 0);
  const covered = new Set(contributed.flatMap(app => app.items.map(item => item.route.split('?')[0])));
  const uncovered = navigation.some(item => !covered.has(item.route));
  if (contributed.length > 0 && !uncovered) return contributed;
  const allFeatures: ShellApp = {id: allFeaturesAppId, label: '', icon: 'apps', items: navigation.map(navigationItem), allFeatures: true};
  return [...contributed, allFeatures];
}

/** Where this device keeps the member's app choices, per workspace and member. */
export type AppPreferenceScope = {workspaceId: string; memberId: string};

/** The storage key of an app choice: the member's own default, or this device's. */
export function appPreferenceKey(kind: 'default' | 'device', scope: AppPreferenceScope): string {
  return `limiara.apps.${kind}.${[scope.workspaceId, scope.memberId].map(encodeURIComponent).join('.')}`;
}

/** A stored app choice; a convenience, so any storage failure means none. */
export function readAppChoice(kind: 'default' | 'device', scope: AppPreferenceScope): string | undefined {
  try {
    return window.localStorage.getItem(appPreferenceKey(kind, scope)) ?? undefined;
  } catch {
    return undefined;
  }
}

/** Keeps an app choice; `undefined` forgets it. Returns whether it was kept. */
export function writeAppChoice(kind: 'default' | 'device', scope: AppPreferenceScope, appId: string | undefined): boolean {
  try {
    const key = appPreferenceKey(kind, scope);
    if (appId === undefined) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, appId);
    return true;
  } catch {
    return false;
  }
}

/**
 * Keeps the one app to open first, as Settings offers it: the member's
 * default, forgetting a choice for this device only, which would win over it.
 * Returns whether it was kept; when it was not, the earlier choices stand.
 */
export function writeOpeningApp(scope: AppPreferenceScope, appId: string): boolean {
  return writeAppChoice('default', scope, appId) && writeAppChoice('device', scope, undefined);
}

export type AppChoices = {device?: string; member?: string};

/**
 * The app shown on start: the first of this device's choice, the member's
 * own default and the first app available. A stored choice the member can no
 * longer use is skipped.
 */
export function defaultApp(apps: readonly ShellApp[], choices: AppChoices): ShellApp | undefined {
  const usable = (id: string | undefined) => (id === undefined ? undefined : apps.find(app => app.id === id));
  return usable(choices.device) ?? usable(choices.member) ?? apps[0];
}

/** The member's default ignoring this device's choice: what "Your default" marks. */
export function memberDefaultApp(apps: readonly ShellApp[], choices: AppChoices): ShellApp | undefined {
  return defaultApp(apps, {member: choices.member});
}

/** The object a route opens, by API name: `/o/<object>` and every page under it. */
export function routeObject(route: string): string | undefined {
  const segment = route.match(/^\/o\/([^/?#]+)/)?.[1];
  return segment ? decodeSegment(segment) : undefined;
}

function includesRoute(app: ShellApp, route: string): boolean {
  const object = routeObject(route);
  if (object !== undefined) return app.items.some(item => item.object === object);
  const path = route.split('?')[0] ?? route;
  return app.items.some(item => {
    const itemPath = item.route.split('?')[0] ?? item.route;
    return path === itemPath || path.startsWith(`${itemPath}/`);
  });
}

/** Routes every app shares: home, settings and the kernel's own pages. */
function sharedRoute(route: string): boolean {
  return route === '/' || route === '/settings' || route.startsWith('/settings/') || route.startsWith('/users/') || route === '/search' || route === '/drafts';
}

/**
 * The app a route opens in. A route the current app includes, or one every
 * app shares, stays in it. Otherwise the first app that includes it, for this
 * visit only; when none does, the current app's navigation is kept.
 */
export function appForRoute(apps: readonly ShellApp[], current: ShellApp | undefined, route: string): ShellApp | undefined {
  if (!current || sharedRoute(route) || includesRoute(current, route)) return current;
  return apps.find(app => includesRoute(app, route)) ?? current;
}

/**
 * The app whose home opens after a tap on what the lock screen shows
 * (ADR 0054 §2): the current app when it lists `object`, else the first
 * that does. Undefined when none lists it.
 */
export function appListingObject(apps: readonly ShellApp[], current: ShellApp | undefined, object: string): ShellApp | undefined {
  const lists = (app: ShellApp) => app.items.some(item => item.object === object);
  return current && lists(current) ? current : apps.find(lists);
}

/**
 * The item of `app` the route shows: for an object, the item of the view the
 * address asks for, else its plain item; otherwise the item whose route is the
 * longest prefix of it.
 */
export function activeAppItem(app: ShellApp | undefined, route: string, search = ''): AppItemContribution | undefined {
  if (!app) return undefined;
  const object = routeObject(route);
  if (object !== undefined) {
    const items = app.items.filter(item => item.object === object);
    const view = new URLSearchParams(search).get('view');
    return items.find(item => item.view !== undefined && item.view === view) ?? items.find(item => item.view === undefined) ?? items[0];
  }
  return app.items
    .filter(item => {
      const itemPath = item.route.split('?')[0] ?? item.route;
      return route === itemPath || route.startsWith(`${itemPath}/`);
    })
    .sort((left, right) => right.route.length - left.route.length)[0];
}
