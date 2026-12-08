import {defineConfig} from 'vite';
import {limiaraCatalogues} from './i18n/vite-plugin';

export default defineConfig(({command}) => ({
  plugins: [limiaraCatalogues()],
  resolve: {
    // Catalogues are precompiled (ADR 0042 §3), so the built bundle leaves
    // the ICU message parser out. Tests and the development server keep it.
    alias: command === 'build' ? [{find: /^@formatjs\/icu-messageformat-parser$/, replacement: '@formatjs/icu-messageformat-parser/no-parser.js'}] : [],
  },
}));
