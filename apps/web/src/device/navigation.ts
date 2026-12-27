// Directions in the member's own maps app (ADR 0041 §3): the iPhone app's
// shell says which of the apps it has and opens the one chosen. The web
// passes on where to, coordinates or an address and nothing else, never a
// link: the shell builds and checks the few each app documents, and names
// the apps, so this page knows none of them. A browser,
// and the Android and desktop shells, have no such command: there the plain
// link to Apple Maps on the web stays.

import {createContext} from 'react';
import {inDeviceShell} from './session';

export const navigationPath = '/api/device/navigation';

/** A directions app as the shell names it: its id, and its own name, the same in every language. */
export type NavigationApp = {id: string; name: string};
const MOST_APPS = 20;
const isId = (value: unknown): value is string => typeof value === 'string' && /^[a-z0-9_-]{1,40}$/.test(value);

/** Where to: a place on the map, or an address on one line. */
export type NavigationTarget = {latitude: number; longitude: number} | {address: string};

export type NavigationClient = {
  /** The directions apps of this phone, in the shell's order; none where the shell opens no directions. */
  apps(signal?: AbortSignal): Promise<NavigationApp[]>;
  /** Whether the phone took it. */
  open(app: string, to: NavigationTarget): Promise<boolean>;
};

const record = (value: unknown): Record<string, unknown> => value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};

export function createNavigationClient(fetcher: typeof fetch = (...args) => fetch(...args)): NavigationClient {
  return {
    async apps(signal) {
      try {
        const response = await fetcher(navigationPath, {signal, cache: 'no-store', headers: {Accept: 'application/json'}});
        const {available, apps} = record(await response.json());
        return response.ok && available === true && Array.isArray(apps) ? apps.slice(0, MOST_APPS).flatMap(app => {
          const {id, name} = record(app);
          return isId(id) && typeof name === 'string' && name.trim() ? [{id, name: name.trim().slice(0, 60)}] : [];
        }) : [];
      } catch {
        return [];
      }
    },
    async open(app, to) {
      const where = 'address' in to ? {address: to.address} : {latitude: to.latitude, longitude: to.longitude};
      try {
        const response = await fetcher(navigationPath, {method: 'POST', cache: 'no-store', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({app, to: where})});
        return response.ok && record(await response.json()).opened === true;
      } catch {
        return false;
      }
    },
  };
}

/** The phone's directions: the native shell's in the app, none in a browser. Tests provide their own. */
export const NavigationContext = createContext<NavigationClient | null>(inDeviceShell() ? createNavigationClient() : null);

/** The app the member chose on this phone. It stays on the phone: another phone may have other apps. */
export const NAVIGATION_APP_KEY = 'limiara.navigation.app.v1';

/** The id of the app kept. It may not be on the phone any more. */
export function readNavigationApp(): string | null {
  try {
    const kept = window.localStorage.getItem(NAVIGATION_APP_KEY);
    return isId(kept) ? kept : null;
  } catch {
    return null;
  }
}

/** Keeps the choice, or forgets it so the member is asked again. Returns whether that was kept. */
export function writeNavigationApp(app: string | null): boolean {
  try {
    if (app) window.localStorage.setItem(NAVIGATION_APP_KEY, app);
    else window.localStorage.removeItem(NAVIGATION_APP_KEY);
    return true;
  } catch {
    return false;
  }
}
