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
 * Release builds offer only languages whose every catalogue was reviewed
 * at the content hash it has now, and never a pseudo-locale. Development
 * and test builds offer every catalogue, plus `en-XA` and `ar-XB`.
 */
import type {Plugin} from 'vite';
import {
  type Catalogue,
  compileMessages,
  languageReviewed,
  LOCALES_DIR,
  mergedWithoutSource,
  PSEUDO_LOCALES,
  type PseudoLocale,
  readCatalogues,
  readManifest,
} from './catalogues';

const INDEX_ID = 'virtual:limiara-locales';
const LOCALE_PREFIX = 'virtual:limiara-locale/';
const RESOLVED = '\0';

export type CataloguePluginOptions = {
  /** Offers the pseudo-locales and unreviewed catalogues. Defaults to every mode but a production build. */
  development?: boolean;
};

export function limiaraCatalogues(options: CataloguePluginOptions = {}): Plugin {
  let development = options.development ?? true;
  const offered = () => {
    const manifest = readManifest();
    const catalogues = readCatalogues(manifest);
    const languages = Object.keys(manifest.catalogues).filter(tag => development || languageReviewed(tag, manifest, catalogues));
    const pseudo = development ? Object.keys(PSEUDO_LOCALES) as PseudoLocale[] : [];
    return {manifest, catalogues, languages, pseudo};
  };

  return {
    name: 'limiara-catalogues',
    enforce: 'pre',
    configResolved(config) {
      if (options.development === undefined) development = !(config.command === 'build' && config.mode === 'production');
    },
    resolveId(id) {
      if (id === INDEX_ID || id.startsWith(LOCALE_PREFIX)) return `${RESOLVED}${id}`;
      return null;
    },
    load(id) {
      if (!id.startsWith(RESOLVED)) return null;
      const name = id.slice(RESOLVED.length);
      if (name !== INDEX_ID && !name.startsWith(LOCALE_PREFIX)) return null;
      const {manifest, catalogues, languages, pseudo} = offered();
      for (const tag of Object.keys(manifest.catalogues)) this.addWatchFile(`${LOCALES_DIR}${tag}.json`);
      this.addWatchFile(`${LOCALES_DIR}catalogues.json`);

      if (name === INDEX_ID) {
        const loaders = [...languages.filter(tag => tag !== manifest.source), ...pseudo]
          .map(tag => `  ${JSON.stringify(tag)}: () => import(${JSON.stringify(`${LOCALE_PREFIX}${tag}`)}),`);
        return [
          `import sourceMessages from ${JSON.stringify(`${LOCALE_PREFIX}${manifest.source}`)};`,
          `export {sourceMessages};`,
          `export const sourceLanguage = ${JSON.stringify(manifest.source)};`,
          `export const languages = ${JSON.stringify(languages)};`,
          `export const pseudoLocales = ${JSON.stringify(pseudo)};`,
          `export const selectable = ${JSON.stringify([...manifest.selectable.filter(tag => languages.includes(tag)), ...pseudo])};`,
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
