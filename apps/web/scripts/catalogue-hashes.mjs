// Prints each catalogue's content hash and critical hash, the values a
// review records (ADR 0042 §8), from the canonical form in
// i18n/catalogues.ts: every message with its English source, merged along
// the catalogue's fallback chain. A reviewer copies the hashes of what
// they reviewed into catalogues.json; the build compares them with the
// catalogues as built.
import {contentHash, criticalHash, readCatalogues, readManifest} from '../i18n/catalogues.ts';

const manifest = readManifest();
const catalogues = readCatalogues(manifest);
const compare = (hash, recorded) => recorded === undefined ? '' : recorded === hash ? ' (matches the review record)' : ' (differs from the review record)';
for (const tag of Object.keys(manifest.catalogues)) {
  if (tag === manifest.source) continue;
  const review = manifest.reviews[tag];
  const content = contentHash(tag, manifest, catalogues);
  const critical = criticalHash(tag, manifest, catalogues);
  console.log(`${tag}\tcontentHash\t${content}${compare(content, review?.contentHash)}`);
  console.log(`${tag}\tcriticalHash\t${critical}${compare(critical, review?.criticalHash)}`);
}
