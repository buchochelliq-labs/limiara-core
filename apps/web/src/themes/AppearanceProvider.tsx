import {createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode} from 'react';
import {applyTheme} from './apply';
import {createNativeChrome} from './native';
import {inDeviceShell} from '../device/session';
import {definitionOf, type OfferedTheme, type ThemesContribution} from './contributions';
import {ORIGINAL, ORIGINAL_ID} from './original';
import {DEFAULT_APPEARANCE, readAppearance, storedAppearance, writeAppearance, type Appearance, type AppearanceScope} from './preference';
import type {AppearanceClient} from './server';
import type {Theme} from './validate';

/** The theme in use: its id, the definition, and whether the host builds it in. */
export type ActiveTheme = {id: string; theme: Theme; builtIn: boolean};

/**
 * Where the last choice went: `local` when no workspace copy is kept here
 * (or nothing was chosen this visit), else whether the workspace has it.
 */
export type AppearanceSaved = 'local' | 'saving' | 'saved' | 'failed';

type AppearanceState = {themes: ThemesContribution; appearance: Appearance; active: ActiveTheme; setAppearance: (next: Appearance) => void; inWorkspace: boolean; saved: AppearanceSaved; retrySave: () => void};

const AppearanceContext = createContext<AppearanceState>({
  themes: {default: ORIGINAL_ID, offered: []},
  appearance: DEFAULT_APPEARANCE,
  active: {id: ORIGINAL_ID, theme: ORIGINAL, builtIn: true},
  setAppearance: () => undefined,
  inWorkspace: false,
  saved: 'local',
  retrySave: () => undefined,
});

export const useAppearance = () => useContext(AppearanceContext);

const builtIn: ActiveTheme = {id: ORIGINAL_ID, theme: ORIGINAL, builtIn: true};
const offeredTheme = (theme: OfferedTheme): ActiveTheme => ({id: theme.id, theme: definitionOf(theme), builtIn: false});

/**
 * The theme a member sees (ADR 0047 §8): their choice if the workspace
 * still offers it, else the workspace's default, else Original. A choice
 * that is no longer offered is kept, so it comes back if the theme does.
 */
export function resolveTheme(themes: ThemesContribution, chosen: string | null): ActiveTheme {
  for (const id of [chosen, themes.default]) {
    if (id === ORIGINAL_ID) return builtIn;
    const theme = themes.offered.find(candidate => candidate.id === id);
    if (theme) return offeredTheme(theme);
  }
  return builtIn;
}

/** How often an open page reads the workspace's copy of an inherited appearance again. */
export const appearanceRefreshMs = 15_000;

/**
 * Keeps the member's appearance for the workspace, and applies it to the
 * shell. With a `client`, the workspace keeps a copy too (ADR 0047 §8): a
 * choice is saved there as well as here, and a device with no choice of
 * its own follows the workspace's copy. The device's choice wins.
 */
export function AppearanceProvider({scope, themes, client, children}: {scope: AppearanceScope; themes: ThemesContribution; client?: AppearanceClient | null; children: ReactNode}) {
  const {workspaceId, userId} = scope;
  const [appearance, setState] = useState<Appearance>(() => readAppearance({workspaceId, userId}));
  const [saved, setSaved] = useState<AppearanceSaved>('local');
  // The latest choice made this visit: an older save never reports over it.
  const latest = useRef<Appearance | null>(null);
  useEffect(() => {
    latest.current = null;
    setSaved('local');
    const here = storedAppearance({workspaceId, userId});
    setState(here ?? DEFAULT_APPEARANCE);
    if (here || !client) return;
    // Read the workspace's copy again when the page comes back and every so
    // often, as the shell does its contributions: a device's sync, or a
    // choice on another device, changes it while this page is open (review
    // on #428). A choice made here, now or earlier, is never replaced.
    const abort = new AbortController();
    let reading = false;
    const follow = () => {
      if (reading || abort.signal.aborted || latest.current !== null || storedAppearance({workspaceId, userId})) return;
      reading = true;
      void client.load(abort.signal).then(kept => {
        reading = false;
        if (!kept || abort.signal.aborted || latest.current !== null) return;
        setState(previous => (previous.theme === kept.theme && previous.mode === kept.mode ? previous : kept));
      }, () => { reading = false; });
    };
    const followWhenVisible = () => { if (document.visibilityState === 'visible') follow(); };
    follow();
    window.addEventListener('focus', follow);
    document.addEventListener('visibilitychange', followWhenVisible);
    const interval = window.setInterval(follow, appearanceRefreshMs);
    return () => {
      abort.abort();
      window.removeEventListener('focus', follow);
      document.removeEventListener('visibilitychange', followWhenVisible);
      window.clearInterval(interval);
    };
  }, [workspaceId, userId, client]);
  const active = useMemo(() => resolveTheme(themes, appearance.theme), [themes, appearance.theme]);
  // On a device, the native parts follow too (ADR 0047 §7).
  const nativeChrome = useMemo(() => (inDeviceShell() ? createNativeChrome() : null), []);
  useEffect(() => {
    applyTheme(active, appearance.mode);
    nativeChrome?.(active.theme, appearance.mode);
  }, [active, appearance.mode, nativeChrome]);
  useEffect(() => () => applyTheme(null, 'system'), []);
  // One save at a time, always of the latest choice (never one in
  // between), so an older choice cannot reach the workspace after a newer.
  const sending = useRef(false);
  const current = useRef(client);
  current.current = client;
  const save = useCallback(() => {
    const sent = latest.current;
    const to = current.current;
    if (!to || !sent || sending.current) return;
    sending.current = true;
    setSaved('saving');
    const done = (kept: boolean) => {
      sending.current = false;
      if (latest.current === sent) setSaved(kept ? 'saved' : 'failed');
      else save();
    };
    to.save(sent).then(() => done(true), () => done(false));
  }, []);
  const setAppearance = useCallback((next: Appearance) => {
    latest.current = next;
    setState(next);
    writeAppearance({workspaceId, userId}, next);
    save();
  }, [workspaceId, userId, save]);
  const retrySave = save;
  const inWorkspace = Boolean(client);
  const value = useMemo(() => ({themes, appearance, active, setAppearance, inWorkspace, saved, retrySave}), [themes, appearance, active, setAppearance, inWorkspace, saved, retrySave]);
  return <AppearanceContext.Provider value={value}>{children}</AppearanceContext.Provider>;
}
