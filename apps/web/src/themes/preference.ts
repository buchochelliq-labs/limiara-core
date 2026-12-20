import {COLOUR_MODES, type ColourMode} from './apply';

/** A member's appearance in one workspace: a theme id, or `null` for the workspace's default. */
export type Appearance = {theme: string | null; mode: ColourMode};
export type AppearanceScope = {workspaceId: string; userId: string};

export const DEFAULT_APPEARANCE: Appearance = {theme: null, mode: 'system'};

/**
 * Where the choice is kept (ADR 0047 §8): on this device, per workspace
 * and member, as the language is (ADR 0042 §2). The workspace keeps a copy
 * (`server.ts`) that a device with no choice of its own follows. Storage that is missing, blocked or holds something else
 * gives the default.
 */
const key = ({workspaceId, userId}: AppearanceScope) => `limiara.appearance.${workspaceId}.${userId}`;
export const isThemeId = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length <= 300;

/** The choice made on this device, or `null` when none was made here. */
export function storedAppearance(scope: AppearanceScope): Appearance | null {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key(scope)) ?? 'null');
    if (typeof stored !== 'object' || stored === null) return null;
    const {theme, mode} = stored as Record<string, unknown>;
    if (!(theme === null || isThemeId(theme)) || !COLOUR_MODES.includes(mode as ColourMode)) return null;
    return {theme, mode: mode as ColourMode};
  } catch {
    return null;
  }
}

export const readAppearance = (scope: AppearanceScope): Appearance => storedAppearance(scope) ?? DEFAULT_APPEARANCE;

export function writeAppearance(scope: AppearanceScope, appearance: Appearance): void {
  try {
    localStorage.setItem(key(scope), JSON.stringify(appearance));
  } catch {
    // Kept for this visit only when storage is unavailable.
  }
}
