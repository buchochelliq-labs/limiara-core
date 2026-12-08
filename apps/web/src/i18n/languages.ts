/**
 * Which language the shell shows (ADR 0042 §1) and how it formats (§7).
 * Pure functions: the provider feeds them the member's choice, the
 * browser's languages and the workspace default.
 */

/** The most preferred languages read, as the server bounds `Accept-Language` (§1). */
export const MAX_PREFERRED_LANGUAGES = 10;

import CLDR_PARENTS_DATA from './cldr-parents.json';

/**
 * CLDR's parent locales: the exceptions to "remove the last subtag", such
 * as `pt-AO` → `pt-PT`, `en-GB` → `en-001`, `es-MX` → `es-419` or
 * `zh-Hant` → the root. Generated from the pinned `cldr-core` package by
 * `pnpm i18n:cldr-parents`, so no language needs a hand-written entry.
 */
const CLDR_PARENTS: Readonly<Record<string, string>> = CLDR_PARENTS_DATA;

/** CLDR's root locale: the end of every chain. */
const ROOT = 'und';

/**
 * Scripts written right to left, for engines without `Intl.Locale`'s text
 * info. The direction follows the script, not the language: Kashmiri in
 * Devanagari is left to right, Kashmiri in Arabic right to left.
 */
const RIGHT_TO_LEFT_SCRIPTS = new Set(['Adlm', 'Arab', 'Hebr', 'Mand', 'Mend', 'Nkoo', 'Rohg', 'Samr', 'Syrc', 'Thaa', 'Yezi']);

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

function localeOf(tag: string): Intl.Locale | null {
  try {
    return new Intl.Locale(tag);
  } catch {
    return null;
  }
}

/**
 * The script a tag is written in: its own, or the likely one for its
 * language and region (`zh-TW` is Traditional Chinese, `sr` Cyrillic).
 */
export function scriptOf(tag: string): string | undefined {
  const locale = localeOf(tag);
  if (!locale) return undefined;
  if (locale.script) return locale.script;
  return localeOf([locale.language, locale.region].filter(Boolean).join('-'))?.maximize().script;
}

/**
 * A tag with its script spelled out: the form tags are compared in, so
 * `zh-TW` and `zh-Hant-TW` are the same language, and `zh` (Simplified)
 * is not `zh-Hant`.
 */
export function withScript(tag: string): string {
  const locale = localeOf(tag);
  if (!locale) return tag;
  return [locale.language, scriptOf(tag), locale.region].filter(Boolean).join('-');
}

/** A tag without its script when the script is the likely one: `pt-Latn-PT` is `pt-PT`. */
function shortForm(tag: string): string {
  const locale = localeOf(tag);
  if (!locale?.script) return tag;
  const short = [locale.language, locale.region].filter(Boolean).join('-');
  return withScript(short) === withScript(tag) ? short : tag;
}

/**
 * The next tag along CLDR's fallback chain, or null at the root. CLDR's
 * parent table comes first; otherwise the last subtag is removed, except
 * that a script other than the language's likely one falls back to the
 * root (`sr-Latn` never falls back to Cyrillic `sr`), as CLDR's
 * `nonlikelyScript` rule says.
 */
export function parentOf(tag: string): string | null {
  const short = shortForm(tag);
  const listed = [short, withScript(tag), tag].map(key => (Object.hasOwn(CLDR_PARENTS, key) ? CLDR_PARENTS[key] : undefined)).find(Boolean);
  if (listed) return listed === ROOT ? null : shortForm(listed);
  const locale = localeOf(short);
  if (!locale) {
    const cut = tag.lastIndexOf('-');
    return cut > 0 ? tag.slice(0, cut) : null;
  }
  if (locale.region) return shortForm([locale.language, scriptOf(short)].filter(Boolean).join('-'));
  return null;
}

/** The tag, then each parent: `pt-AO`, `pt-PT`, `pt`; `zh-TW`, `zh-Hant`. */
export function fallbackChain(tag: string): string[] {
  const chain: string[] = [];
  for (let current: string | null = shortForm(tag); current && !chain.includes(current); current = parentOf(current)) chain.push(current);
  return chain;
}

/** The first language along a candidate's chain that the build ships, if any. */
export function bestMatch(candidate: string, available: readonly string[]): string | null {
  const tag = canonicalTag(candidate);
  if (!tag) return null;
  const byForm = new Map(available.map(item => [withScript(item).toLowerCase(), item]));
  for (const step of fallbackChain(tag)) {
    const match = byForm.get(withScript(step).toLowerCase());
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

type LocaleWithTextInfo = Intl.Locale & {getTextInfo?: () => {direction?: string}; textInfo?: {direction?: string}};

/** The direction a language is written in: `Intl`'s text info where the engine has it, else by its script. */
export function directionOf(tag: string): 'ltr' | 'rtl' {
  const locale = localeOf(tag) as LocaleWithTextInfo | null;
  if (!locale) return 'ltr';
  try {
    const info = typeof locale.getTextInfo === 'function' ? locale.getTextInfo() : locale.textInfo;
    if (info?.direction === 'rtl' || info?.direction === 'ltr') return info.direction;
  } catch {
    // Fall back to the script.
  }
  const script = scriptOf(tag);
  return script && RIGHT_TO_LEFT_SCRIPTS.has(script) ? 'rtl' : 'ltr';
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
