/**
 * Adds a language to the shell's catalogues (ADR 0042 §10): the files and
 * records a new language needs, with no code change. Runs in Node only,
 * through `pnpm i18n:add-language <tag>`.
 *
 * - A language (`de`, `pl`, `ja`) gets a full catalogue seeded with the
 *   English source, for its translator to replace message by message, and
 *   a glossary to fill in.
 * - A regional variant of a language that already has a catalogue
 *   (`pt-BR` over `pt`, `es-419` over `es`) gets an empty catalogue that
 *   holds only the messages that differ from its parent, and shares its
 *   language's glossary.
 *
 * Both start with pending reviews, so release builds do not offer them
 * until they are translated and reviewed (§8). What is left to do is what
 * the catalogue checks report, which the script prints.
 */
import {existsSync, mkdirSync, writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {
  type Catalogue,
  type CatalogueManifest,
  checkCatalogues,
  checkGlossaries,
  contentHash,
  criticalHash,
  GLOSSARY_DIR,
  type Glossary,
  glossaryKey,
  LOCALES_DIR,
  readCatalogues,
  readGlossaries,
  readManifest,
  scriptOf,
  scriptsOf,
} from './catalogues.ts';

export type AddLanguageOptions = {
  /** The catalogue it falls back to: by default its language's, if there is one, else the source. */
  parent?: string;
  /** Lists it in Settings → Language once a release build offers it. On by default. */
  selectable?: boolean;
  dir?: string;
};

export type AddedLanguage = {
  tag: string;
  parent: string;
  overridesOnly: boolean;
  /** The files it wrote, relative to the catalogues' folder. */
  written: string[];
  /** What the checks still report: the translation and review left to do. */
  remaining: string[];
  /** Ids whose message is still the English source: most need translating, a few (a product name) may stay. */
  untranslated: string[];
};

/** The pending review a new catalogue starts with. */
const PENDING = {reviewer: 'pending agent review', criticalReviewer: 'pending CODEOWNERS review with back-translation'} as const;

/** A tag in canonical form, with only language, script and region; refused otherwise. */
export function languageTag(tag: string): string {
  let locale: Intl.Locale;
  try {
    locale = new Intl.Locale(tag);
  } catch {
    throw new Error(`${JSON.stringify(tag)} is not a BCP 47 language tag`);
  }
  const canonical = [locale.language, locale.script, locale.region].filter(Boolean).join('-');
  if (canonical !== tag) throw new Error(`write the tag as ${canonical}, without extensions`);
  if (/^(qa[a-t]|x-)/i.test(locale.language) || /^(XA|XB)$/.test(locale.region ?? '')) throw new Error(`${tag} is a private-use or pseudo-locale tag`);
  if (!scriptsOf(canonical)) throw new Error(`${tag}'s script writes no language`);
  return canonical;
}

function writeJson(path: string, value: unknown): void {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);
}

/**
 * A hash no catalogue has: a new catalogue's reviews start with it, so a
 * reviewer records the hashes of what they reviewed (`pnpm i18n:hashes`)
 * rather than those of the untranslated scaffold.
 */
export const PLACEHOLDER_HASH = `sha256-${'0'.repeat(64)}`;

/** Records the catalogue's pending reviews. */
function recordPendingReview(manifest: CatalogueManifest, tag: string): void {
  manifest.reviews[tag] = {reviewer: PENDING.reviewer, contentHash: PLACEHOLDER_HASH, criticalReviewer: PENDING.criticalReviewer, criticalHash: PLACEHOLDER_HASH};
}

/** Ids whose message a catalogue still has as the English source. */
export function untranslatedIds(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): string[] {
  const source = catalogues[manifest.source] ?? {};
  const catalogue = catalogues[tag] ?? {};
  return Object.keys(catalogue).filter(id => catalogue[id] === source[id]).sort();
}

export function addLanguage(requested: string, options: AddLanguageOptions = {}): AddedLanguage {
  const dir = options.dir ?? LOCALES_DIR;
  const tag = languageTag(requested);
  const manifest = readManifest(dir);
  if (manifest.catalogues[tag]) throw new Error(`${tag} already has a catalogue`);
  const language = tag.split('-')[0] ?? tag;
  // A variant falls back to its language only when both are written in the same script.
  const sameScript = (other: string) => scriptOf(other) === scriptOf(tag);
  const parent = options.parent ?? (language !== tag && Object.hasOwn(manifest.catalogues, language) && sameScript(language) ? language : manifest.source);
  if (!Object.hasOwn(manifest.catalogues, parent)) throw new Error(`the parent ${parent} is not a catalogue`);
  if (parent !== manifest.source && !sameScript(parent)) throw new Error(`${tag} is written in ${scriptOf(tag)}, its parent ${parent} in ${scriptOf(parent)}`);
  const overridesOnly = parent !== manifest.source;

  const catalogues = readCatalogues(manifest, dir);
  const catalogue: Catalogue = overridesOnly ? {} : {...catalogues[manifest.source]};
  const written = [`${tag}.json`];
  writeJson(join(dir, `${tag}.json`), catalogue);
  catalogues[tag] = catalogue;

  const glossaries = readGlossaries(manifest, dir);
  const shared = glossaryKey(tag);
  if (!glossaries[tag] && !glossaries[shared]) {
    // The words every glossary fixes, from the first one there is, for the translator to translate.
    const words = Object.values(glossaries)[0]?.terms.map(term => ({source: term.source, translation: ''})) ?? [];
    const glossary: Glossary = {language: shared, variant: '', address: '', terms: words};
    mkdirSync(join(dir, GLOSSARY_DIR), {recursive: true});
    const path = join(dir, GLOSSARY_DIR, `${shared}.json`);
    if (!existsSync(path)) {
      writeJson(path, glossary);
      written.push(`${GLOSSARY_DIR}/${shared}.json`);
    }
  }

  manifest.catalogues[tag] = overridesOnly ? {parent, overridesOnly: true} : {parent};
  if (options.selectable !== false) manifest.selectable.push(tag);
  recordPendingReview(manifest, tag);
  writeJson(join(dir, 'catalogues.json'), manifest);
  written.push('catalogues.json');

  const remaining = [
    ...checkCatalogues(manifest, catalogues).filter(problem => problem.startsWith(`${tag}: `)),
    ...checkGlossaries(manifest, readGlossaries(manifest, dir)).filter(problem => problem.includes(`/${shared}.json`) || problem.startsWith(`${tag}: `)),
  ];
  return {tag, parent, overridesOnly, written, remaining, untranslated: untranslatedIds(tag, manifest, catalogues)};
}
