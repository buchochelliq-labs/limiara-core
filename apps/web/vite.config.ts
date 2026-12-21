import {defineConfig} from 'vite';
import {limiaraCatalogues} from './i18n/vite-plugin';

export default defineConfig(({command}) => ({
  // Only the development server and the tests offer unreviewed catalogues and
  // the pseudo-locales (ADR 0042 §8); every build is a release build. The
  // TestFlight workflow alone sets LIMIARA_PREVIEW_LANGUAGES=1, which adds
  // the languages catalogues.json lists as previews (§10).
  plugins: [limiaraCatalogues({development: command === 'serve', previews: process.env.LIMIARA_PREVIEW_LANGUAGES === '1'})],
  resolve: {
    // Catalogues are precompiled (ADR 0042 §3), so the built bundle leaves
    // the ICU message parser out. Tests and the development server keep it.
    alias: command === 'build' ? [{find: /^@formatjs\/icu-messageformat-parser$/, replacement: '@formatjs/icu-messageformat-parser/no-parser.js'}] : [],
  },
}));
