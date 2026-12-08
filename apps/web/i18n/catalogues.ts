/**
 * The shell's message catalogues (ADR 0042 §3, §8): loading, the fallback
 * chain, content hashes, the CI checks and compilation through the
 * FormatJS command-line tool. Runs in Node only, in the Vite build and in
 * the tests; nothing here reaches the browser bundle.
 */
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {mkdtempSync, readFileSync, rmSync, writeFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {tmpdir} from 'node:os';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {parse, TYPE, type MessageFormatElement} from '@formatjs/icu-messageformat-parser';

export const LOCALES_DIR = fileURLToPath(new URL('../src/locales/', import.meta.url));

/** A catalogue file: stable, namespaced ids to ICU MessageFormat messages. */
export type Catalogue = Record<string, string>;

export type CatalogueEntry = {
  /** The catalogue it falls back to; the source has none. */
  parent: string | null;
  /** Holds only the messages that differ from its parent (`pt-PT` over `pt`). */
  overridesOnly?: boolean;
};

export type ReviewRecord = {
  /** Who reviewed the catalogue, an agent or a person. */
  reviewer: string;
  /** The hash of the catalogue file the reviewer reviewed (`contentHash`). */
  contentHash: string;
  /** The second reviewer of critical messages, from CODEOWNERS (§8). */
  criticalReviewer: string;
};

export type CatalogueManifest = {
  source: string;
  catalogues: Record<string, CatalogueEntry>;
  /** The languages a member can choose in Settings → Language, in order. */
  selectable: string[];
  /** Ids of security-critical messages (§8): confirmations, destructive verbs, grants, sign-in, wipe, reveal. */
  critical: string[];
  reviews: Record<string, ReviewRecord>;
};

/** Pseudo-locales for development and test builds only (§8), with the FormatJS transform each uses. */
export const PSEUDO_LOCALES = {'en-XA': 'en-XA', 'ar-XB': 'en-XB'} as const;
export type PseudoLocale = keyof typeof PSEUDO_LOCALES;

/** A review that has not happened yet; such a catalogue is not offered in release builds. */
export const PENDING_REVIEW = /^pending\b/i;

export function readManifest(dir = LOCALES_DIR): CatalogueManifest {
  return JSON.parse(readFileSync(join(dir, 'catalogues.json'), 'utf8')) as CatalogueManifest;
}

export function readCatalogue(tag: string, dir = LOCALES_DIR): Catalogue {
  const value: unknown = JSON.parse(readFileSync(join(dir, `${tag}.json`), 'utf8'));
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error(`${tag}.json is not an object of messages`);
  for (const [id, message] of Object.entries(value)) {
    if (typeof message !== 'string') throw new Error(`${tag}.json: ${id} is not a string`);
  }
  return value as Catalogue;
}

export function readCatalogues(manifest = readManifest(), dir = LOCALES_DIR): Record<string, Catalogue> {
  return Object.fromEntries(Object.keys(manifest.catalogues).map(tag => [tag, readCatalogue(tag, dir)]));
}

/** The chain a catalogue falls back along, itself first, ending at the source. */
export function chainOf(tag: string, manifest: CatalogueManifest): string[] {
  const chain: string[] = [];
  let current: string | null = tag;
  while (current) {
    if (chain.includes(current)) throw new Error(`catalogues.json: the fallback chain of ${tag} loops`);
    const entry: CatalogueEntry | undefined = manifest.catalogues[current];
    if (!entry) throw new Error(`catalogues.json: ${current} is not a catalogue`);
    chain.push(current);
    current = entry.parent;
  }
  return chain;
}

/**
 * A language's catalogue merged along its chain, without the source: what
 * its chunk carries. Missing ids fall back to the source at run time.
 */
export function mergedWithoutSource(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): Catalogue {
  const chain = chainOf(tag, manifest).filter(item => item !== manifest.source).reverse();
  return Object.assign({}, ...chain.map(item => catalogues[item] ?? {})) as Catalogue;
}

/** The full catalogue a language shows: the source, then each catalogue down its chain. */
export function merged(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): Catalogue {
  return {...catalogues[manifest.source], ...mergedWithoutSource(tag, manifest, catalogues)};
}

function canonical(catalogue: Catalogue): string {
  return JSON.stringify(Object.fromEntries(Object.keys(catalogue).sort().map(id => [id, catalogue[id]])));
}

/** The content hash a review is bound to: SHA-256 over the catalogue's ids and messages, ids sorted. */
export function contentHash(catalogue: Catalogue): string {
  return `sha256-${createHash('sha256').update(canonical(catalogue), 'utf8').digest('hex')}`;
}

/**
 * Whether a catalogue's review covers its content as built: reviewed by
 * someone (not pending), and the recorded hash matches. A language is
 * offered in release builds only when every catalogue on its chain is.
 */
export function reviewCovers(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): boolean {
  if (tag === manifest.source) return true;
  const review = manifest.reviews[tag];
  const catalogue = catalogues[tag];
  if (!review || !catalogue) return false;
  return !PENDING_REVIEW.test(review.reviewer) && review.contentHash === contentHash(catalogue);
}

export function languageReviewed(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): boolean {
  return chainOf(tag, manifest).every(item => reviewCovers(item, manifest, catalogues));
}

// ---------------------------------------------------------------------------
// Checks (ADR 0042 §3, §4 "Text", §8). Each returns problems as sentences.

/** Controls, format characters (bidirectional controls, zero-width characters, the byte order mark), private use and unassigned. */
const FORBIDDEN_CHARACTER = /[\p{Cc}\p{Cf}\p{Co}\p{Cn}]/u;

export function textProblems(tag: string, id: string, message: string): string[] {
  const problems: string[] = [];
  if (message.normalize('NFC') !== message) problems.push(`${tag}: ${id} is not in Unicode normalisation form NFC`);
  const forbidden = message.match(FORBIDDEN_CHARACTER);
  if (forbidden) problems.push(`${tag}: ${id} contains U+${forbidden[0].codePointAt(0)?.toString(16).toUpperCase().padStart(4, '0')}, a control, format, private-use or unassigned character`);
  if (message !== message.trim()) problems.push(`${tag}: ${id} has leading or trailing whitespace`);
  if (message.length === 0) problems.push(`${tag}: ${id} is empty`);
  return problems;
}

/**
 * What a message takes from its caller: each argument with its kind, each
 * tag, and each select's closed set of values. Plural categories differ by
 * language (CLDR), so they are not compared.
 */
export function signature(elements: MessageFormatElement[]): string[] {
  const found = new Set<string>();
  const walk = (items: MessageFormatElement[]) => {
    for (const element of items) {
      switch (element.type) {
        case TYPE.argument: found.add(`{${element.value}}`); break;
        case TYPE.number: found.add(`{${element.value}, number}`); break;
        case TYPE.date: found.add(`{${element.value}, date}`); break;
        case TYPE.time: found.add(`{${element.value}, time}`); break;
        case TYPE.plural:
          found.add(`{${element.value}, ${element.pluralType === 'ordinal' ? 'selectordinal' : 'plural'}}`);
          for (const option of Object.values(element.options)) walk(option.value);
          break;
        case TYPE.select:
          found.add(`{${element.value}, select, ${Object.keys(element.options).sort().join('|')}}`);
          for (const option of Object.values(element.options)) walk(option.value);
          break;
        case TYPE.tag:
          found.add(`<${element.value}>`);
          walk(element.children);
          break;
        default: break;
      }
    }
  };
  walk(elements);
  return [...found].sort();
}

export function parseMessage(message: string): MessageFormatElement[] {
  return parse(message, {requiresOtherClause: true});
}

/**
 * Every check CI runs on the catalogues:
 * - each full catalogue has exactly the source's ids, and an overrides-only
 *   catalogue no id the source lacks;
 * - every message parses as ICU MessageFormat, with the same arguments,
 *   tags and select values as the source;
 * - every message is NFC text without Cc, Cf, Co or Cn characters;
 * - every critical id exists, and every non-source catalogue has a review
 *   record with a well-formed hash.
 */
export function checkCatalogues(manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): string[] {
  const problems: string[] = [];
  const source = catalogues[manifest.source];
  if (!source) return [`the source catalogue ${manifest.source} is missing`];
  const sourceSignatures = new Map<string, string>();
  for (const [id, message] of Object.entries(source)) {
    if (!/^[a-z][a-z0-9_]*(\.[a-z0-9_]+)+$/.test(id)) problems.push(`${manifest.source}: ${id} is not a stable, namespaced id (lower-case words joined by dots)`);
    problems.push(...textProblems(manifest.source, id, message));
    try {
      sourceSignatures.set(id, signature(parseMessage(message)).join(' '));
    } catch (error) {
      problems.push(`${manifest.source}: ${id} does not parse as ICU MessageFormat (${(error as Error).message})`);
    }
  }
  for (const [tag, entry] of Object.entries(manifest.catalogues)) {
    if (tag === manifest.source) continue;
    const catalogue = catalogues[tag];
    if (!catalogue) { problems.push(`${tag}: the catalogue file is missing`); continue; }
    for (const id of Object.keys(catalogue)) if (!(id in source)) problems.push(`${tag}: ${id} is not in the source catalogue`);
    if (!entry.overridesOnly) for (const id of Object.keys(source)) if (!(id in catalogue)) problems.push(`${tag}: ${id} is missing`);
    for (const [id, message] of Object.entries(catalogue)) {
      problems.push(...textProblems(tag, id, message));
      let translated: string;
      try {
        translated = signature(parseMessage(message)).join(' ');
      } catch (error) {
        problems.push(`${tag}: ${id} does not parse as ICU MessageFormat (${(error as Error).message})`);
        continue;
      }
      const expected = sourceSignatures.get(id);
      if (expected !== undefined && expected !== translated) problems.push(`${tag}: ${id} takes [${translated}] but the source takes [${expected}]`);
    }
    const review = manifest.reviews[tag];
    if (!review) problems.push(`${tag}: no review record`);
    else {
      if (!review.reviewer.trim()) problems.push(`${tag}: the review record names no reviewer`);
      if (!/^sha256-[0-9a-f]{64}$/.test(review.contentHash)) problems.push(`${tag}: the review record's content hash is not a SHA-256 hash`);
    }
  }
  for (const id of manifest.critical) if (!(id in source)) problems.push(`critical: ${id} is not in the source catalogue`);
  for (const tag of manifest.selectable) if (!manifest.catalogues[tag]) problems.push(`selectable: ${tag} is not a catalogue`);
  return problems;
}

// ---------------------------------------------------------------------------
// Compilation, through the FormatJS command-line tool (`formatjs compile --ast`).

const require = createRequire(import.meta.url);

function formatjsCli(): string {
  return join(dirname(require.resolve('@formatjs/cli/package.json')), 'bin', 'formatjs');
}

/**
 * Compiles messages to the abstract syntax tree react-intl formats from,
 * so the bundle needs no message parser. With a pseudo-locale, the tool
 * rewrites the English messages: `en-XA` accents and lengthens them,
 * bracketed; `en-XB` (served as `ar-XB`) mirrors them right to left.
 */
export function compileMessages(catalogue: Catalogue, pseudo?: (typeof PSEUDO_LOCALES)[PseudoLocale]): Record<string, MessageFormatElement[]> {
  if (Object.keys(catalogue).length === 0) return {};
  const dir = mkdtempSync(join(tmpdir(), 'limiara-locales-'));
  try {
    const input = join(dir, 'messages.json');
    writeFileSync(input, JSON.stringify(catalogue));
    const args = [formatjsCli(), 'compile', input, '--format', 'simple', '--ast', ...(pseudo ? ['--pseudo-locale', pseudo] : [])];
    const output = execFileSync(process.execPath, args, {encoding: 'utf8', maxBuffer: 64 * 1024 * 1024});
    return JSON.parse(output) as Record<string, MessageFormatElement[]>;
  } finally {
    rmSync(dir, {recursive: true, force: true});
  }
}
