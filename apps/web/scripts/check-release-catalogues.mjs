// Checks a release build's languages (ADR 0042 §8), after `vite build`:
// - the catalogue plugin recorded what the build offers (i18n-offered.json),
//   and it offers no pseudo-locale, and only languages whose every catalogue
//   is reviewed at the hashes it has now or that catalogues.json lists as a
//   preview (ADR 0042 §10);
// - no chunk names the `en-XA` or `ar-XB` pseudo-locales or carries
//   pseudo-accented text.
import {existsSync, readdirSync, readFileSync, statSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {previewLanguages, readCatalogues, readManifest, releaseProblems} from '../i18n/catalogues.ts';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const files = (dir) => readdirSync(dir).flatMap(name => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? files(path) : [path];
});
const problems = [];

const offeredFile = join(dist, 'i18n-offered.json');
if (!existsSync(offeredFile)) problems.push(`${offeredFile} is missing: the catalogue plugin did not record what the build offers`);
else {
  const manifest = readManifest();
  problems.push(...releaseProblems(JSON.parse(readFileSync(offeredFile, 'utf8')), manifest, readCatalogues(manifest)));
}

// FormatJS's en-XA output doubles accented vowels, as in "Ħḗḗŀŀǿǿ".
const pseudoText = /[ȧḗīǿŭ]{2}/u;
for (const file of files(dist).filter(path => /\.(js|html|json)$/.test(path))) {
  const text = readFileSync(file, 'utf8');
  for (const tag of ['en-XA', 'ar-XB']) if (text.includes(tag)) problems.push(`${file} names the pseudo-locale ${tag}`);
  if (pseudoText.test(text)) problems.push(`${file} carries pseudo-accented text`);
}
if (problems.length) {
  console.error(`The release build's languages fail their checks:\n${problems.join('\n')}`);
  process.exit(1);
}
const offered = existsSync(offeredFile) ? JSON.parse(readFileSync(offeredFile, 'utf8')) : {};
const preview = offered.previews === true ? previewLanguages(readManifest()) : [];
console.log(`Release build: only reviewed${preview.length ? ` or preview (${preview.join(', ')})` : ''} languages, and no pseudo-locales.`);
