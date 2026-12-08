import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {describe, expect, it} from 'vitest';
import parents from '../src/i18n/cldr-parents.json';

const require = createRequire(import.meta.url);

describe('CLDR parent locales (ADR 0042 §1)', () => {
  it('match the pinned cldr-core package; run pnpm i18n:cldr-parents after updating it', () => {
    const data = JSON.parse(readFileSync(require.resolve('cldr-core/supplemental/parentLocales.json'), 'utf8')) as {
      supplemental: {parentLocales: {parentLocale: Record<string, string>; _localeRules?: {parentLocale?: Record<string, string>}}};
    };
    expect(parents).toEqual(data.supplemental.parentLocales.parentLocale);
    // languages.ts applies CLDR's one locale rule itself: a script other than the language's likely one falls back to the root.
    expect(data.supplemental.parentLocales._localeRules?.parentLocale ?? {}).toEqual({nonlikelyScript: 'root'});
  });
});
