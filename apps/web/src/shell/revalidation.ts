import type {ThemesContribution} from '../themes/contributions';

/**
 * What a revalidation of the contributions changes. The shell rebuilds its
 * pages on a new revision, which loses unsaved state. The workspace's
 * default theme is left out of the revision (review on #417), so a new
 * default is taken on its own, without a rebuild.
 */
export function revalidated(
  latest: {activationRevision: string; themes?: ThemesContribution},
  loaded: {revision: string; themes?: ThemesContribution},
): 'same' | 'themes' | 'revision' {
  if (latest.activationRevision !== loaded.revision) return 'revision';
  return (latest.themes?.default ?? null) === (loaded.themes?.default ?? null) ? 'same' : 'themes';
}

/**
 * What a refused revalidation means for the pages: `locked` is a phone whose
 * files cannot be read until it is unlocked, `passing` a failure of the
 * connection or the server, and `final` anything else: signed out, no
 * access, a workspace that is gone, a lease that ran out.
 */
export function refusalOf(reason: unknown): 'locked' | 'passing' | 'final' {
  const {status, code} = (typeof reason === 'object' && reason !== null ? reason : {}) as {status?: unknown; code?: unknown};
  if (status === 409 && code === 'storage.workspace_locked') return 'locked';
  // Without a status there was no answer. One that is no answer of the API's, whatever its status, will not pass.
  return typeof status !== 'number' || status >= 500 || status === 408 || status === 429 ? 'passing' : 'final';
}

/** How long the pages are kept, with the app in front, while their features cannot be read. */
export const HOLD_MS = 60_000;
/** How long a read may go without an answer before the pages count as held. It goes on after that. */
export const HOLD_AFTER_MS = 10_000;
/** How long after each failed read the next one starts; the last stays. */
export const HOLD_RETRY_MS: readonly [number, ...number[]] = [1_000, 2_000, 4_000, 8_000];
