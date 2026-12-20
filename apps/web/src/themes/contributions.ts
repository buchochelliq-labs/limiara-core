import {ORIGINAL_ID} from './original';
import {themeFromApi, validThemeName, type Theme} from './validate';

/** A theme a workspace offers: a plugin's, known as `<plugin>:<name>`. */
export type OfferedTheme = Theme & {id: string; plugin: string};
/** The `themes` block of the UI contributions (ADR 0047 §8). */
export type ThemesContribution = {default: string; offered: OfferedTheme[]};

/** The most themes read: eight a plugin, from a bounded number of plugins. */
export const MAX_OFFERED_THEMES = 64;

const isPluginId = (value: unknown): value is string => typeof value === 'string' && value.length <= 200 && /^[a-z0-9][a-z0-9_.-]*$/.test(value);

function offeredFromApi(value: unknown): OfferedTheme | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null;
  const {id, plugin, ...rest} = value as Record<string, unknown>;
  if (!isPluginId(plugin) || typeof rest.name !== 'string' || !validThemeName(rest.name) || id !== `${plugin}:${rest.name}`) return null;
  const theme = themeFromApi(rest);
  return theme ? {...theme, id, plugin} : null;
}

/**
 * The themes the contributions carry, read as inert data: each one is
 * checked with the validator and dropped if it fails, as is one of the
 * wrong shape or a second with the same id. A missing block, or a default
 * the workspace does not offer, gives Original.
 */
export function themesFromApi(value: unknown): ThemesContribution {
  const block = typeof value === 'object' && value !== null ? value as Record<string, unknown> : {};
  const offered: OfferedTheme[] = [];
  for (const entry of Array.isArray(block.offered) ? block.offered : []) {
    if (offered.length === MAX_OFFERED_THEMES) break;
    const theme = offeredFromApi(entry);
    if (theme && !offered.some(known => known.id === theme.id)) offered.push(theme);
  }
  const fallback = typeof block.default === 'string' && offered.some(theme => theme.id === block.default) ? block.default : ORIGINAL_ID;
  return {default: fallback, offered};
}

/** An offered theme's definition alone, as the validator and the stylesheet take it. */
export function definitionOf(offered: OfferedTheme): Theme {
  const {id: _id, plugin: _plugin, ...definition} = offered;
  return definition;
}
