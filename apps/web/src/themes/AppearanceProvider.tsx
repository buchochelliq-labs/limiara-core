import {createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode} from 'react';
import {applyTheme} from './apply';
import {definitionOf, type OfferedTheme, type ThemesContribution} from './contributions';
import {ORIGINAL, ORIGINAL_ID} from './original';
import {DEFAULT_APPEARANCE, readAppearance, writeAppearance, type Appearance, type AppearanceScope} from './preference';
import type {Theme} from './validate';

/** The theme in use: its id, the definition, and whether the host builds it in. */
export type ActiveTheme = {id: string; theme: Theme; builtIn: boolean};

type AppearanceState = {themes: ThemesContribution; appearance: Appearance; active: ActiveTheme; setAppearance: (next: Appearance) => void};

const AppearanceContext = createContext<AppearanceState>({
  themes: {default: ORIGINAL_ID, offered: []},
  appearance: DEFAULT_APPEARANCE,
  active: {id: ORIGINAL_ID, theme: ORIGINAL, builtIn: true},
  setAppearance: () => undefined,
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

/** Keeps the member's appearance for the workspace, and applies it to the shell. */
export function AppearanceProvider({scope, themes, children}: {scope: AppearanceScope; themes: ThemesContribution; children: ReactNode}) {
  const {workspaceId, userId} = scope;
  const [appearance, setState] = useState<Appearance>(() => readAppearance({workspaceId, userId}));
  useEffect(() => { setState(readAppearance({workspaceId, userId})); }, [workspaceId, userId]);
  const active = useMemo(() => resolveTheme(themes, appearance.theme), [themes, appearance.theme]);
  useEffect(() => { applyTheme(active, appearance.mode); }, [active, appearance.mode]);
  useEffect(() => () => applyTheme(null, 'system'), []);
  const setAppearance = useCallback((next: Appearance) => {
    setState(next);
    writeAppearance({workspaceId, userId}, next);
  }, [workspaceId, userId]);
  const value = useMemo(() => ({themes, appearance, active, setAppearance}), [themes, appearance, active, setAppearance]);
  return <AppearanceContext.Provider value={value}>{children}</AppearanceContext.Provider>;
}
