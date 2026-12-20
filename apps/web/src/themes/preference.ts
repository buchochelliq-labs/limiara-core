import {COLOUR_MODES, type ColourMode} from './apply';

/** A member's appearance in one workspace: a theme id, or `null` for the workspace's default. */
export type Appearance = {theme: string | null; mode: ColourMode};
export type AppearanceScope = {workspaceId: string; userId: string};

export const DEFAULT_APPEARANCE: Appearance = {theme: null, mode: 'system'};

/**
 * Where the choice is kept (ADR 0047 §8): on this device, per workspace
 * and member, as the language is (ADR 0042 §2), until it becomes a member
 * preference. Storage that is missing, blocked or holds something else
 * gives the default.
 */
const key = ({workspaceId, userId}: AppearanceScope) => `limiara.appearance.${workspaceId}.${userId}`;
const isThemeId = (value: unknown): value is string => typeof value === 'string' && value.length > 0 && value.length <= 300;

export function readAppearance(scope: AppearanceScope): Appearance {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(key(scope)) ?? 'null');
    if (typeof stored !== 'object' || stored === null) return DEFAULT_APPEARANCE;
    const {theme, mode} = stored as Record<string, unknown>;
    if (!(theme === null || isThemeId(theme)) || !COLOUR_MODES.includes(mode as ColourMode)) return DEFAULT_APPEARANCE;
    return {theme, mode: mode as ColourMode};
  } catch {
    return DEFAULT_APPEARANCE;
  }
}

export function writeAppearance(scope: AppearanceScope, appearance: Appearance): void {
  try {
    localStorage.setItem(key(scope), JSON.stringify(appearance));
  } catch {
    // Kept for this visit only when storage is unavailable.
  }
}
