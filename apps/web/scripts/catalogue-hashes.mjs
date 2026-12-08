// Prints each catalogue's content hash, the value a review records
// (ADR 0042 §8). A reviewer copies the hash of the content they reviewed
// into catalogues.json; CI compares it with the catalogue as built.
import {createHash} from 'node:crypto';
import {readFileSync} from 'node:fs';
import {fileURLToPath} from 'node:url';

const dir = fileURLToPath(new URL('../src/locales/', import.meta.url));
const manifest = JSON.parse(readFileSync(`${dir}catalogues.json`, 'utf8'));
for (const tag of Object.keys(manifest.catalogues)) {
  const catalogue = JSON.parse(readFileSync(`${dir}${tag}.json`, 'utf8'));
  const canonical = JSON.stringify(Object.fromEntries(Object.keys(catalogue).sort().map(id => [id, catalogue[id]])));
  const hash = `sha256-${createHash('sha256').update(canonical, 'utf8').digest('hex')}`;
  const recorded = manifest.reviews[tag]?.contentHash;
  console.log(`${tag}\t${hash}${recorded === undefined ? '' : recorded === hash ? '\t(matches the review record)' : '\t(differs from the review record)'}`);
}
