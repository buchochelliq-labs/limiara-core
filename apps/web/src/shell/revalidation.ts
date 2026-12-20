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
