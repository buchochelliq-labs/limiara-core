// Checks the release build carries no pseudo-locale (ADR 0042 §8): no
// `en-XA` or `ar-XB` tag and no pseudo-accented catalogue in any chunk.
import {readdirSync, readFileSync, statSync} from 'node:fs';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';

const dist = fileURLToPath(new URL('../dist/', import.meta.url));
const files = (dir) => readdirSync(dir).flatMap(name => {
  const path = join(dir, name);
  return statSync(path).isDirectory() ? files(path) : [path];
});
// FormatJS's en-XA output doubles accented vowels, as in "Ħḗḗŀŀǿǿ".
const pseudoText = /[ȧḗīǿŭ]{2}/u;
const problems = [];
for (const file of files(dist).filter(path => /\.(js|html|json)$/.test(path))) {
  const text = readFileSync(file, 'utf8');
  for (const tag of ['en-XA', 'ar-XB']) if (text.includes(tag)) problems.push(`${file} names the pseudo-locale ${tag}`);
  if (pseudoText.test(text)) problems.push(`${file} carries pseudo-accented text`);
}
if (problems.length) {
  console.error(`The release build carries pseudo-locales:\n${problems.join('\n')}`);
  process.exit(1);
}
console.log('Release build: no pseudo-locales.');
