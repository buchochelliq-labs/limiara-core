import {COLOUR_MODES, type ColourMode} from './apply';
import {isThemeId, type Appearance} from './preference';

/**
 * The member's appearance kept in the workspace (ADR 0047 §8), so their
 * choice follows them to another browser. It is the caller's own: the
 * server takes the member from the session.
 */
export type AppearanceClient = {
  /** What the member chose, or `null` when they have not, or it cannot be read. */
  load(signal?: AbortSignal): Promise<Appearance | null>;
  /** Keeps the choice; rejects when it could not be kept. */
  save(appearance: Appearance): Promise<void>;
};

/**
 * Whether the workspace keeps a copy of the member's choice here: always in
 * a browser, and on a device only for a synced workspace, whose bridge
 * answers from the replica and sends a choice with the next sync. A local
 * workspace has no server to keep it, so the device keeps its own.
 */
export const workspaceKeepsAppearance = (inDevice: boolean, mode: unknown): boolean => !inDevice || mode === 'replica';

export function createAppearanceClient(workspaceId: string, fetcher: typeof fetch = (...args) => fetch(...args)): AppearanceClient {
  const url = `/api/v1/workspaces/${encodeURIComponent(workspaceId)}/me/appearance`;
  return {
    load: async signal => {
      try {
        const response = await fetcher(url, {signal, credentials: 'same-origin', headers: {accept: 'application/json'}});
        if (!response.ok) return null;
        const {chosen, theme, mode} = await response.json() as Record<string, unknown>;
        if (chosen !== true || !(theme === null || isThemeId(theme)) || !COLOUR_MODES.includes(mode as ColourMode)) return null;
        return {theme, mode: mode as ColourMode};
      } catch {
        return null;
      }
    },
    save: async appearance => {
      const response = await fetcher(url, {method: 'PUT', credentials: 'same-origin', headers: {'content-type': 'application/json', accept: 'application/json'}, body: JSON.stringify({theme: appearance.theme, mode: appearance.mode})});
      if (!response.ok) throw new Error(`appearance not saved (${response.status})`);
    },
  };
}
