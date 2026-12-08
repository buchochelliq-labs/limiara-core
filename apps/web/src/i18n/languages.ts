/**
 * Which language the shell shows (ADR 0042 §1) and how it formats (§7).
 * Pure functions: the provider feeds them the member's choice, the
 * browser's languages and the workspace default.
 */

/** The most preferred languages read, as the server bounds `Accept-Language` (§1). */
export const MAX_PREFERRED_LANGUAGES = 10;

/**
 * CLDR parent locales that are not the tag with its last subtag removed:
 * Portuguese outside Brazil follows European Portuguese, and English
 * outside the United States follows `en-001`, which falls back to `en`.
 */
const CLDR_PARENTS: Readonly<Record<string, string>> = {
  'pt-AO': 'pt-PT', 'pt-CH': 'pt-PT', 'pt-CV': 'pt-PT', 'pt-GQ': 'pt-PT', 'pt-GW': 'pt-PT', 'pt-LU': 'pt-PT',
  'pt-MO': 'pt-PT', 'pt-MZ': 'pt-PT', 'pt-ST': 'pt-PT', 'pt-TL': 'pt-PT',
  'en-150': 'en-001', 'en-AU': 'en-001', 'en-GB': 'en-001', 'en-IE': 'en-001', 'en-IN': 'en-001', 'en-NZ': 'en-001', 'en-ZA': 'en-001',
  'en-001': 'en',
};

/** Languages written right to left, by their language subtag. */
const RIGHT_TO_LEFT = new Set(['ar', 'arc', 'ckb', 'dv', 'fa', 'he', 'ks', 'ps', 'sd', 'ug', 'ur', 'yi']);

/**
 * A tag in canonical form, keeping only language, script and region: no
 * private-use, Unicode or transformed-content extensions. Null when it is
 * not a well-formed BCP 47 tag.
 */
export function canonicalTag(tag: string): string | null {
  if (typeof tag !== 'string' || tag.length === 0 || tag.length > 64) return null;
  try {
    const locale = new Intl.Locale(tag);
    return [locale.language, locale.script, locale.region].filter(Boolean).join('-');
  } catch {
    return null;
  }
}

/** The next tag along CLDR's fallback chain, or null after the bare language. */
export function parentOf(tag: string): string | null {
  const parent = CLDR_PARENTS[tag];
  if (parent) return parent;
  const cut = tag.lastIndexOf('-');
  return cut > 0 ? tag.slice(0, cut) : null;
}

/** The tag, then each parent: `pt-AO`, `pt-PT`, `pt`. */
export function fallbackChain(tag: string): string[] {
  const chain: string[] = [];
  for (let current: string | null = tag; current && !chain.includes(current); current = parentOf(current)) chain.push(current);
  return chain;
}

/** The first language along a candidate's chain that the build ships, if any. */
export function bestMatch(candidate: string, available: readonly string[]): string | null {
  const tag = canonicalTag(candidate);
  if (!tag) return null;
  const byLowerCase = new Map(available.map(item => [item.toLowerCase(), item]));
  for (const step of fallbackChain(tag)) {
    const match = byLowerCase.get(step.toLowerCase());
    if (match) return match;
  }
  return null;
}

export type LanguageInputs = {
  /** The member's in-app choice (§2), if they made one. */
  choice?: string | null;
  /** The browser's or device's preferred languages, most preferred first. */
  preferred?: readonly string[];
  /** The workspace's default language (§1). */
  workspaceDefault?: string | null;
};

/**
 * Resolves the language (§1): the member's choice, then each preferred
 * language in order, then the workspace's default, then the source. Each
 * candidate is matched along its CLDR chain, and only the first candidate
 * that matches is used, so the shell never mixes languages.
 */
export function resolveLanguage(inputs: LanguageInputs, available: readonly string[], source = 'en'): string {
  const candidates = [
    inputs.choice,
    ...(inputs.preferred ?? []).slice(0, MAX_PREFERRED_LANGUAGES),
    inputs.workspaceDefault,
    source,
  ];
  for (const candidate of candidates) {
    if (!candidate) continue;
    const match = bestMatch(candidate, available);
    if (match) return match;
  }
  return source;
}

export function directionOf(tag: string): 'ltr' | 'rtl' {
  const language = tag.split('-')[0]?.toLowerCase() ?? '';
  return RIGHT_TO_LEFT.has(language) ? 'rtl' : 'ltr';
}

/**
 * The format locale (§7): the resolved language joined with the device's
 * region, so English read in Portugal formats as `en-PT`. The region is
 * that of the first preferred language that names one, or else the
 * resolved language's own. Pseudo-locales, which development and test
 * builds pass, format as English.
 */
export function formatLocaleFor(language: string, preferred: readonly string[] = [], pseudoLocales: readonly string[] = []): string {
  // Pseudo-locales format as English: they test layout, not formats.
  const base = pseudoLocales.includes(language) ? 'en' : language;
  let region: string | undefined;
  for (const candidate of preferred.slice(0, MAX_PREFERRED_LANGUAGES)) {
    const tag = canonicalTag(candidate);
    if (!tag) continue;
    try {
      region = new Intl.Locale(tag).region;
    } catch {
      region = undefined;
    }
    if (region) break;
  }
  try {
    const locale = new Intl.Locale(base);
    const joined = [locale.language, locale.script, region ?? locale.region].filter(Boolean).join('-');
    return Intl.getCanonicalLocales(joined)[0] ?? base;
  } catch {
    return 'en';
  }
}

/** A language's name in that language, as Settings → Language lists it (§2). */
export function ownName(tag: string): string {
  try {
    const name = new Intl.DisplayNames([tag], {type: 'language', languageDisplay: 'standard', fallback: 'code'}).of(tag) ?? tag;
    return name.charAt(0).toLocaleUpperCase(tag) + name.slice(1);
  } catch {
    return tag;
  }
}
