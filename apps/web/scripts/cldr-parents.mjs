// Writes src/i18n/cldr-parents.json: CLDR's parent locales (ADR 0042 §1),
// the exceptions to "remove the last subtag" that the fallback chain
// follows. Taken from the pinned cldr-core package, so a new language
// needs no hand-written entry; i18n/cldr-parents.test.ts fails when the
// file and the package disagree. Run after updating cldr-core:
//   pnpm i18n:cldr-parents
import {readFileSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';

const require = createRequire(import.meta.url);
const data = JSON.parse(readFileSync(require.resolve('cldr-core/supplemental/parentLocales.json'), 'utf8'));
const parents = data.supplemental.parentLocales.parentLocale;
const sorted = Object.fromEntries(Object.keys(parents).sort().map(key => [key, parents[key]]));
const target = new URL('../src/i18n/cldr-parents.json', import.meta.url);
writeFileSync(target, `${JSON.stringify(sorted, null, 2)}\n`);
console.log(`Wrote ${Object.keys(sorted).length} parent locales from cldr-core ${require('cldr-core/package.json').version}.`);
