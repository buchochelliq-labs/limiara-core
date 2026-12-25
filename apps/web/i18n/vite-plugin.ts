/**
 * Serves the shell's catalogues to the bundle (ADR 0042 §3, §8):
 *
 * - `virtual:limiara-locales` holds the source language's messages, the
 *   languages this build offers, and a fixed map from each language to
 *   the import of its chunk, so no import path is ever built from a tag;
 * - `virtual:limiara-locale/<tag>` is one language's messages, merged
 *   along its fallback chain and precompiled to ICU syntax trees by the
 *   FormatJS command-line tool, so the bundle carries no message parser.
 *
 * Release builds, the default, offer only languages whose every catalogue
 * was reviewed at the hashes it has now, and never a pseudo-locale; they
 * record what they offer in `i18n-offered.json`, which
 * `scripts/check-release-catalogues.mjs` checks after the build. Only a
 * build that asks for development (the development server and the tests)
 * offers every catalogue, plus `en-XA` and `ar-XB`. Every build runs the
 * catalogue checks first: a failure stops a build, and the development
 * server warns.
 */
import type {Plugin} from 'vite';
import {
  type Catalogue,
  checkCatalogues,
  checkGlossaries,
  compileMessages,
  languageReviewed,
  LOCALES_DIR,
  mergedWithoutSource,
  PSEUDO_LOCALES,
  type OfferedLanguages,
  type PseudoLocale,
  previewLanguages,
  readCatalogues,
  readCodeOwners,
  readGlossaries,
  readManifest,
} from './catalogues';

const INDEX_ID = 'virtual:limiara-locales';
const LOCALE_PREFIX = 'virtual:limiara-locale/';
const RESOLVED = '\0';

/** Where the build records what it offers, next to the bundle. */
export const OFFERED_FILE = 'i18n-offered.json';

export type CataloguePluginOptions = {
  /**
   * Offers the pseudo-locales and unreviewed catalogues. Off unless asked
   * for: no mode or command turns it on by itself.
   */
  development?: boolean;
  /**
   * Offers the languages catalogues.json lists as previews, before their
   * review (ADR 0042 §10). Only the TestFlight build asks for it; off
   * otherwise, so no other release build offers them.
   */
  previews?: boolean;
  /** The catalogues' folder; the tests point it elsewhere. */
  dir?: string;
};

export function limiaraCatalogues(options: CataloguePluginOptions = {}): Plugin {
  const development = options.development === true;
  const previews = options.previews === true;
  const dir = options.dir ?? LOCALES_DIR;
  let building = true;
  const offered = () => {
    const manifest = readManifest(dir);
    const catalogues = readCatalogues(manifest, dir);
    const owners = readCodeOwners();
    const preview = previews ? previewLanguages(manifest) : [];
    const languages = Object.keys(manifest.catalogues).filter(tag => development || preview.includes(tag) || languageReviewed(tag, manifest, catalogues, owners));
    const pseudo = development ? Object.keys(PSEUDO_LOCALES) as PseudoLocale[] : [];
    const selectable = [...manifest.selectable.filter(tag => languages.includes(tag)), ...pseudo];
    // What Settings marks as a preview: a listed preview the build offers, reviewed or not.
    const marked = (manifest.preview ?? []).filter(tag => selectable.includes(tag) && (development || preview.includes(tag)));
    return {manifest, catalogues, owners, languages, pseudo, selectable, marked};
  };

  return {
    name: 'limiara-catalogues',
    enforce: 'pre',
    configResolved(config) {
      building = config.command === 'build';
    },
    buildStart() {
      const {manifest, catalogues, owners} = offered();
      const problems = [...checkCatalogues(manifest, catalogues, owners), ...checkGlossaries(manifest, readGlossaries(manifest, dir))];
      if (!problems.length) return;
      const message = `The message catalogues fail their checks:\n${problems.join('\n')}`;
      if (building) this.error(message);
      else this.warn(message);
    },
    generateBundle() {
      const {languages, pseudo, selectable} = offered();
      const record: OfferedLanguages = {development, languages, pseudoLocales: pseudo, selectable, previews};
      this.emitFile({type: 'asset', fileName: OFFERED_FILE, source: JSON.stringify(record)});
    },
    resolveId(id) {
      if (id === INDEX_ID || id.startsWith(LOCALE_PREFIX)) return `${RESOLVED}${id}`;
      return null;
    },
    load(id) {
      if (!id.startsWith(RESOLVED)) return null;
      const name = id.slice(RESOLVED.length);
      if (name !== INDEX_ID && !name.startsWith(LOCALE_PREFIX)) return null;
      const {manifest, catalogues, languages, pseudo, selectable, marked} = offered();
      for (const tag of Object.keys(manifest.catalogues)) this.addWatchFile(`${dir}${tag}.json`);
      this.addWatchFile(`${dir}catalogues.json`);

      if (name === INDEX_ID) {
        const loaders = [...languages.filter(tag => tag !== manifest.source), ...pseudo]
          .map(tag => `  ${JSON.stringify(tag)}: () => import(${JSON.stringify(`${LOCALE_PREFIX}${tag}`)}),`);
        return [
          `import sourceMessages from ${JSON.stringify(`${LOCALE_PREFIX}${manifest.source}`)};`,
          `export {sourceMessages};`,
          `export const sourceLanguage = ${JSON.stringify(manifest.source)};`,
          `export const languages = ${JSON.stringify(languages)};`,
          `export const pseudoLocales = ${JSON.stringify(pseudo)};`,
          `export const selectable = ${JSON.stringify(selectable)};`,
          `export const preview = ${JSON.stringify(marked)};`,
          `export const firstDays = ${JSON.stringify(Object.fromEntries(languages.flatMap(tag => { const day = manifest.catalogues[tag]?.firstDayOfWeek; return day === undefined ? [] : [[tag, day]]; })))};`,
          `export const loaders = {`,
          ...loaders,
          `};`,
        ].join('\n');
      }

      const tag = name.slice(LOCALE_PREFIX.length);
      let messages: Catalogue;
      let transform: (typeof PSEUDO_LOCALES)[PseudoLocale] | undefined;
      if ((pseudo as string[]).includes(tag)) {
        messages = catalogues[manifest.source] ?? {};
        transform = PSEUDO_LOCALES[tag as PseudoLocale];
      } else if (tag === manifest.source) {
        messages = catalogues[manifest.source] ?? {};
      } else if (languages.includes(tag)) {
        messages = mergedWithoutSource(tag, manifest, catalogues);
      } else {
        this.error(`${tag} is not a language this build offers`);
      }
      return `export default ${JSON.stringify(compileMessages(messages, transform))};`;
    },
  };
}
