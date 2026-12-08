import {cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {afterEach, beforeEach, describe, expect, it} from 'vitest';
import {bestMatch, directionOf, resolveLanguage} from '../src/i18n/languages';
import {addLanguage, languageTag} from './add-language';
import {
  type Catalogue,
  checkCatalogues,
  checkGlossaries,
  contentHash,
  criticalHash,
  type Glossary,
  languageReviewed,
  LOCALES_DIR,
  readCatalogues,
  readGlossaries,
  readManifest,
} from './catalogues';
import {limiaraCatalogues} from './vite-plugin';

const OWNERS = ['@n1ckyb'];

let dir: string;
beforeEach(() => {
  dir = `${mkdtempSync(join(tmpdir(), 'locales-'))}/`;
  cpSync(LOCALES_DIR, dir, {recursive: true});
});
afterEach(() => rmSync(dir, {recursive: true, force: true}));

const readJson = <T>(name: string) => JSON.parse(readFileSync(join(dir, name), 'utf8')) as T;
const writeJson = (name: string, value: unknown) => writeFileSync(join(dir, name), JSON.stringify(value, null, 2));

/** Stands in for a translator: every message rewritten, its placeholders and plural forms kept, the forms the language needs added. */
function translate(catalogue: Catalogue, word: string, forms: string[]): Catalogue {
  return Object.fromEntries(Object.entries(catalogue).map(([id, message]) => {
    let text = message.replace(/^([^{<]*)/, `${word} `).trimEnd();
    if (text.endsWith(' ')) text = text.trimEnd();
    for (const form of forms) text = text.replace(/(plural, [^]*?)other \{/g, (match, head: string) => head.includes(`${form} {`) ? match : `${head}${form} {${word} #} other {`);
    return [id, text];
  }));
}

function fillGlossary(language: string, word: string) {
  const glossary = readJson<Glossary>(`glossary/${language}.json`);
  writeJson(`glossary/${language}.json`, {...glossary, variant: `Test ${language}`, address: 'Formal.', terms: glossary.terms.map(term => ({...term, translation: `${word} ${term.source}`}))});
}

/** Both reviews recorded at the catalogue's current hashes, as the reviewers would after reviewing it. */
function review(tag: string) {
  const manifest = readManifest(dir);
  const catalogues = readCatalogues(manifest, dir);
  manifest.reviews[tag] = {
    reviewer: 'independent agent review', contentHash: contentHash(tag, manifest, catalogues),
    criticalReviewer: '@n1ckyb', criticalHash: criticalHash(tag, manifest, catalogues),
  };
  writeJson('catalogues.json', manifest);
}

/** What a release build of the catalogues in `dir` offers. */
function releaseIndex(): {languages: string[]; selectable: string[]} {
  const plugin = limiaraCatalogues({dir}) as unknown as Record<string, (this: unknown, ...args: unknown[]) => unknown>;
  const context = {addWatchFile: () => undefined, emitFile: () => '', warn: () => undefined, error: (message: string) => { throw new Error(message); }};
  plugin.configResolved!.call(context, {command: 'build'});
  plugin.buildStart!.call(context, {});
  const index = String(plugin.load!.call(context, '\0virtual:limiara-locales'));
  const read = (name: string) => JSON.parse(index.match(new RegExp(`export const ${name} = (.*);`))?.[1] ?? 'null') as string[];
  return {languages: read('languages'), selectable: read('selectable')};
}

describe('adding a language needs no code change (ADR 0042 §10)', () => {
  it('scaffolds a language, which ships once translated and reviewed', () => {
    const added = addLanguage('de', {dir});
    expect(added).toMatchObject({tag: 'de', parent: 'en', overridesOnly: false, written: ['de.json', 'glossary/de.json', 'catalogues.json']});
    expect(added.untranslated.length).toBe(Object.keys(readJson<Catalogue>('en.json')).length);
    expect(added.remaining).toEqual(['glossary/de.json: no variant', 'glossary/de.json: no address', expect.stringMatching(/^glossary\/de\.json: term 1 needs a source and a translation$/), ...Array(added.remaining.length - 3).fill(expect.stringMatching(/^glossary\/de\.json: term \d+ needs/))]);
    // A build stops until the glossary is filled in.
    expect(() => releaseIndex()).toThrow(/glossary\/de\.json: no variant/);

    writeJson('de.json', translate(readJson<Catalogue>('de.json'), 'Übersetzt', []));
    fillGlossary('de', 'Übersetzt');
    const manifest = readManifest(dir);
    expect([...checkCatalogues(manifest, readCatalogues(manifest, dir), OWNERS), ...checkGlossaries(manifest, readGlossaries(manifest, dir))]).toEqual([]);
    expect(releaseIndex().languages).not.toContain('de');

    review('de');
    expect(languageReviewed('de', readManifest(dir), readCatalogues(readManifest(dir), dir), OWNERS)).toBe(true);
    expect(releaseIndex()).toMatchObject({languages: expect.arrayContaining(['de']), selectable: expect.arrayContaining(['de'])});
    expect(resolveLanguage({preferred: ['de-AT']}, ['en', 'pt', 'pt-PT', 'de'])).toBe('de');
  });

  it('asks for the plural forms the language needs', () => {
    const added = addLanguage('pl', {dir});
    expect(added.remaining.filter(problem => problem.startsWith('pl: '))).toEqual(expect.arrayContaining([
      expect.stringMatching(/^pl: shell\.launcher\.enabled_count has no few form for \{count\}, which this language uses for counts such as 2$/),
      expect.stringMatching(/^pl: shell\.launcher\.enabled_count has no many form for \{count\}/),
    ]));
    writeJson('pl.json', translate(readJson<Catalogue>('pl.json'), 'Przetłumaczono', ['few', 'many']));
    const manifest = readManifest(dir);
    expect(checkCatalogues(manifest, readCatalogues(manifest, dir), OWNERS).filter(problem => problem.startsWith('pl: '))).toEqual([]);
  });

  it('adds a regional variant over its language, sharing its glossary', () => {
    const added = addLanguage('pt-BR', {dir});
    expect(added).toMatchObject({parent: 'pt', overridesOnly: true, written: ['pt-BR.json', 'catalogues.json'], remaining: [], untranslated: []});
    expect(readJson<Catalogue>('pt-BR.json')).toEqual({});
    expect(bestMatch('pt-BR', ['en', 'pt', 'pt-PT', 'pt-BR'])).toBe('pt-BR');
    expect(bestMatch('pt-AO', ['en', 'pt', 'pt-PT', 'pt-BR'])).toBe('pt-PT');
  });

  it('works for a language in another script, written right to left', () => {
    const added = addLanguage('ar', {dir});
    writeJson('ar.json', translate(readJson<Catalogue>('ar.json'), 'مترجم', ['zero', 'two', 'few', 'many']));
    fillGlossary('ar', 'مترجم');
    const manifest = readManifest(dir);
    expect([...checkCatalogues(manifest, readCatalogues(manifest, dir), OWNERS), ...checkGlossaries(manifest, readGlossaries(manifest, dir))]).toEqual([]);
    review('ar');
    const offered = releaseIndex();
    expect(added.parent).toBe('en');
    expect(offered.languages).toContain('ar');
    expect(offered.selectable).toContain('ar');
    expect(directionOf('ar')).toBe('rtl');
  });

  it('never makes a variant in another script fall back to its language', () => {
    addLanguage('sr', {dir});
    const latin = addLanguage('sr-Latn', {dir});
    expect(latin).toMatchObject({parent: 'en', overridesOnly: false, written: ['sr-Latn.json', 'glossary/sr-Latn.json', 'catalogues.json']});
    const manifest = readManifest(dir);
    expect(checkCatalogues({...manifest, catalogues: {...manifest.catalogues, 'sr-Latn': {parent: 'sr', overridesOnly: true}}}, readCatalogues(manifest, dir), OWNERS))
      .toContain('sr-Latn: falls back to sr, written in another script (Latn, not Cyrl)');
    expect(() => addLanguage('zh-Hant', {dir, parent: 'pt'})).toThrow(/zh-Hant is written in Hant, its parent pt in Latn/);
  });

  it('records placeholder hashes, so a review must take the hashes of what it reviewed', () => {
    addLanguage('de', {dir});
    const review = readManifest(dir).reviews.de!;
    expect(review.contentHash).toBe(`sha256-${'0'.repeat(64)}`);
    expect(review.criticalHash).toBe(`sha256-${'0'.repeat(64)}`);
  });

  it('refuses a tag whose script writes no language', () => {
    expect(() => languageTag('en-Zyyy')).toThrow(/writes no language/);
  });

  it('refuses a tag that is malformed, private-use, a pseudo-locale or already there', () => {
    expect(() => languageTag('not a tag')).toThrow(/not a BCP 47 language tag/);
    expect(() => languageTag('de-de')).toThrow(/write the tag as de-DE/);
    expect(() => languageTag('de-u-nu-latn')).toThrow(/without extensions/);
    expect(() => languageTag('qaa')).toThrow(/private-use or pseudo-locale/);
    expect(() => languageTag('en-XA')).toThrow(/private-use or pseudo-locale/);
    expect(() => addLanguage('pt', {dir})).toThrow(/pt already has a catalogue/);
    expect(() => addLanguage('de', {dir, parent: 'fr'})).toThrow(/the parent fr is not a catalogue/);
  });
});
