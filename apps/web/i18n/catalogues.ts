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
  /**
   * The day its weeks start on, where that is decided for the language
   * rather than taken from CLDR (§7), counted as `Intl` does: 1 is Monday,
   * 7 Sunday. Each catalogue states its own; none comes from its parent, so
   * a regional catalogue keeps its region's week unless it says otherwise.
   */
  firstDayOfWeek?: number;
};

export type ReviewRecord = {
  /**
   * Who reviewed the catalogue: `independent agent review`, or a handle
   * that `.github/CODEOWNERS` names for the catalogues. A value starting
   * with `pending` records a review still to come.
   */
  reviewer: string;
  /** The hash of what the reviewer reviewed (`contentHash`): every message with its English source. */
  contentHash: string;
  /** The second reviewer of the critical messages (§8): a CODEOWNERS handle, or `pending …`. */
  criticalReviewer: string;
  /** The hash of what the critical reviewer reviewed (`criticalHash`): the critical list, and each critical message with its source. */
  criticalHash: string;
};

export type CatalogueManifest = {
  source: string;
  catalogues: Record<string, CatalogueEntry>;
  /** The languages a member can choose in Settings → Language, in order. */
  selectable: string[];
  /**
   * Languages a release build for testers offers before their review is
   * recorded (§10). Each must be selectable; its fallback chain comes with
   * it. Only a build that asks for previews offers them; every other release
   * build, the App Store's included, offers reviewed languages only.
   */
  preview?: string[];
  /** Ids of security-critical messages (§8): confirmations, destructive verbs, grants, sign-in, wipe, reveal. */
  critical: string[];
  reviews: Record<string, ReviewRecord>;
};

/** Pseudo-locales for development and test builds only (§8), with the FormatJS transform each uses. */
export const PSEUDO_LOCALES = {'en-XA': 'en-XA', 'ar-XB': 'en-XB'} as const;
export type PseudoLocale = keyof typeof PSEUDO_LOCALES;

/** A review that has not happened yet; such a catalogue is not offered in release builds. */
export const PENDING_REVIEW = /^pending\b/i;

/**
 * The keys an object in a JSON text repeats. `JSON.parse` keeps the last
 * of them silently, so a second copy of a message could hide the reviewed
 * one; the catalogues refuse them instead.
 */
export function duplicateKeys(text: string): string[] {
  const found: string[] = [];
  const objects: (Set<string> | null)[] = [];
  for (let index = 0; index < text.length; index += 1) {
    const character = text[index];
    if (character === '"') {
      let end = index + 1;
      while (end < text.length && text[end] !== '"') end += text[end] === '\\' ? 2 : 1;
      let next = end + 1;
      while (/\s/.test(text[next] ?? '')) next += 1;
      const object = objects[objects.length - 1];
      if (text[next] === ':' && object) {
        const key = JSON.parse(text.slice(index, end + 1)) as string;
        if (object.has(key)) found.push(key);
        object.add(key);
      }
      index = end;
    } else if (character === '{') objects.push(new Set());
    else if (character === '[') objects.push(null);
    else if (character === '}' || character === ']') objects.pop();
  }
  return found;
}

/** Reads a JSON file, refusing repeated keys. */
export function readJson(path: string): unknown {
  const text = readFileSync(path, 'utf8');
  const value: unknown = JSON.parse(text);
  const repeated = duplicateKeys(text);
  if (repeated.length) throw new Error(`${path} repeats ${repeated.map(key => JSON.stringify(key)).join(', ')}`);
  return value;
}

export function readManifest(dir = LOCALES_DIR): CatalogueManifest {
  return readJson(join(dir, 'catalogues.json')) as CatalogueManifest;
}

export function readCatalogue(tag: string, dir = LOCALES_DIR): Catalogue {
  const value: unknown = readJson(join(dir, `${tag}.json`));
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

// ---------------------------------------------------------------------------
// Reviews (ADR 0042 §8).

/** Accepted as a catalogue's reviewer besides a CODEOWNERS handle: the independent agent reviewer of §8. */
export const INDEPENDENT_AGENT_REVIEW = 'independent agent review';

/** Where the repository's CODEOWNERS file is, and the path in it that owns the catalogues. */
export const CODEOWNERS_PATH = fileURLToPath(new URL('../../../.github/CODEOWNERS', import.meta.url));
const CATALOGUES_PATH = 'apps/web/src/locales/';

/** The handles CODEOWNERS names for the catalogues; none when the file or the line is missing. */
export function readCodeOwners(path = CODEOWNERS_PATH): string[] {
  let text: string;
  try {
    text = readFileSync(path, 'utf8');
  } catch {
    return [];
  }
  const owners: string[] = [];
  for (const line of text.split('\n')) {
    const [pattern, ...handles] = line.replace(/#.*/, '').trim().split(/\s+/);
    if (pattern && pattern.replace(/^\//, '') === CATALOGUES_PATH) owners.push(...handles.filter(handle => /^@[\w.-]+(\/[\w.-]+)?$/.test(handle)));
  }
  return owners;
}

/** Whether a review record names an accepted reviewer: the independent agent review, or a catalogue owner. */
export function reviewerAccepted(reviewer: string, owners: readonly string[]): boolean {
  return reviewer === INDEPENDENT_AGENT_REVIEW || owners.includes(reviewer);
}

/** The critical reviewer must be a catalogue owner from CODEOWNERS (§8). */
export function criticalReviewerAccepted(reviewer: string, owners: readonly string[]): boolean {
  return owners.includes(reviewer);
}

/**
 * Each message a language shows, with its English source: `[id, source,
 * shown]` for every source id, ids sorted. A regional catalogue shows its
 * merged result (`pt-PT` over `pt` over `en`), so a change to the source
 * or to any catalogue on the chain changes what was reviewed.
 */
export function reviewedPairs(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>, ids?: readonly string[]): [string, string, string][] {
  const source = catalogues[manifest.source] ?? {};
  const shown = merged(tag, manifest, catalogues);
  const wanted = ids ? new Set(ids) : null;
  return Object.keys(source).filter(id => !wanted || wanted.has(id)).sort().map(id => [id, source[id] ?? '', shown[id] ?? '']);
}

function hashOf(value: unknown): string {
  return `sha256-${createHash('sha256').update(JSON.stringify(value), 'utf8').digest('hex')}`;
}

/** The content hash a review is bound to: SHA-256 over `reviewedPairs`, as JSON. */
export function contentHash(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): string {
  return hashOf({language: tag, messages: reviewedPairs(tag, manifest, catalogues)});
}

/**
 * The hash a critical review is bound to: the critical list itself, so
 * removing an id from it is a change, and each critical message with its
 * source.
 */
export function criticalHash(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>): string {
  const critical = [...new Set(manifest.critical)].sort();
  return hashOf({language: tag, critical, messages: reviewedPairs(tag, manifest, catalogues, critical)});
}

/**
 * Whether a catalogue's review covers it as built: an accepted reviewer at
 * the current content hash, and a CODEOWNERS reviewer of its critical
 * messages at the current critical hash. A language is offered in release
 * builds only when every catalogue on its chain is covered.
 */
export function reviewCovers(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>, owners: readonly string[] = readCodeOwners()): boolean {
  if (tag === manifest.source) return true;
  const review = manifest.reviews[tag];
  if (!review || !catalogues[tag]) return false;
  return reviewerAccepted(review.reviewer, owners)
    && review.contentHash === contentHash(tag, manifest, catalogues)
    && criticalReviewerAccepted(review.criticalReviewer, owners)
    && review.criticalHash === criticalHash(tag, manifest, catalogues);
}

export function languageReviewed(tag: string, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>, owners: readonly string[] = readCodeOwners()): boolean {
  return chainOf(tag, manifest).every(item => reviewCovers(item, manifest, catalogues, owners));
}

/** The catalogues the manifest's previews bring into a release build: each preview and the chain it falls back along, short of the source. */
export function previewLanguages(manifest: CatalogueManifest): string[] {
  const tags = new Set<string>();
  for (const tag of manifest.preview ?? []) {
    if (!manifest.catalogues[tag] || !manifest.selectable.includes(tag)) continue;
    for (const item of chainOf(tag, manifest)) if (item !== manifest.source) tags.add(item);
  }
  return [...tags].sort();
}

/** What a build offers, as the catalogue plugin records it in `i18n-offered.json`. */
export type OfferedLanguages = {development: boolean; languages: string[]; pseudoLocales: string[]; selectable: string[]; previews?: boolean};

/** Why a release build may not ship with what it offers: a development build, a pseudo-locale, or a language not reviewed as built. */
export function releaseProblems(offered: OfferedLanguages, manifest: CatalogueManifest, catalogues: Record<string, Catalogue>, owners: readonly string[] = readCodeOwners()): string[] {
  const problems: string[] = [];
  // Previews count only in a build that asked for them (§10).
  const preview = offered.previews === true ? previewLanguages(manifest) : [];
  if (offered.development) problems.push('the catalogues were built for development');
  for (const tag of offered.pseudoLocales) problems.push(`the build offers the pseudo-locale ${tag}`);
  for (const tag of new Set([...offered.languages, ...offered.selectable])) {
    if (tag in PSEUDO_LOCALES) problems.push(`the build offers the pseudo-locale ${tag}`);
    else if (!manifest.catalogues[tag]) problems.push(`the build offers ${tag}, which is not a catalogue`);
    else if (!preview.includes(tag) && !languageReviewed(tag, manifest, catalogues, owners)) problems.push(`the build offers ${tag}, which is not reviewed as built`);
  }
  return problems;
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

/**
 * The plural forms a language needs for whole counts, with a count that
 * takes each (CLDR's rules, through `Intl.PluralRules`): Polish needs
 * `few` (2) and `many` (5), Arabic `zero`, `two`, `few` and `many`.
 * Counts up to 9,999 decide, so the `many` form French, Spanish, Italian
 * and Portuguese keep for exact millions may fall back to `other`.
 */
const pluralForms = new Map<string, Map<string, number>>();
export function requiredPluralForms(tag: string, type: 'cardinal' | 'ordinal'): Map<string, number> {
  const key = `${tag} ${type}`;
  const cached = pluralForms.get(key);
  if (cached) return cached;
  const forms = new Map<string, number>();
  try {
    const rules = new Intl.PluralRules(tag, {type});
    for (let count = 0; count < 10_000; count += 1) {
      const form = rules.select(count);
      if (!forms.has(form)) forms.set(form, count);
    }
  } catch {
    forms.set('other', 0);
  }
  pluralForms.set(key, forms);
  return forms;
}

/** Every plural in a message has each form its language needs; an exact match (`=0`) does not stand in for one. */
export function pluralProblems(tag: string, id: string, elements: MessageFormatElement[]): string[] {
  const problems: string[] = [];
  const walk = (items: MessageFormatElement[]) => {
    for (const element of items) {
      if (element.type === TYPE.plural) {
        const kind = element.pluralType === 'ordinal' ? 'ordinal' : 'cardinal';
        for (const [form, example] of requiredPluralForms(tag, kind)) {
          if (!(form in element.options)) problems.push(`${tag}: ${id} has no ${form} form for {${element.value}}, which this language uses for counts such as ${example}`);
        }
        for (const option of Object.values(element.options)) walk(option.value);
      } else if (element.type === TYPE.select) {
        for (const option of Object.values(element.options)) walk(option.value);
      } else if (element.type === TYPE.tag) {
        walk(element.children);
      }
    }
  };
  walk(elements);
  return problems;
}

export function parseMessage(message: string): MessageFormatElement[] {
  return parse(message, {requiresOtherClause: true});
}

const SHA256 = /^sha256-[0-9a-f]{64}$/;

/**
 * Punctuation, symbols and spaces any language's messages may use, with
 * ICU's own syntax: ASCII digits and punctuation, typographic quotes and
 * dashes of every script's conventions (« », „ “, ‹ ›, ¿ ¡), and the
 * currency signs and arrows the shell draws. Each is written as a code
 * point, so none is read as syntax of the pattern.
 */
const SHARED_CHARACTERS = '0123456789   .,;:!?…\'’‘‚"“”„«»‹›()[]{}<>/\\-–—·•#%&*+=@_|~^$€£¥₹₽₺₩₪→←⌘¡¿§°×';
const codePoints = (characters: string) => [...characters].map(character => `\\u{${character.codePointAt(0)?.toString(16)}}`).join('');

/**
 * The script a tag is written in: its own, or the likely one for its
 * language and region. The same rule as `scriptOf` in
 * `src/i18n/languages.ts`, kept here because the build's scripts run this
 * file in Node, which does not load that module's JSON import.
 */
export function scriptOf(tag: string): string | undefined {
  try {
    const locale = new Intl.Locale(tag);
    if (locale.script) return locale.script;
    return new Intl.Locale([locale.language, locale.region].filter(Boolean).join('-')).maximize().script;
  } catch {
    return undefined;
  }
}

/** Han, kana and Hangul add the ideographic space and full-width punctuation, never full-width letters. */
const CJK_SCRIPTS = new Set(['Hani', 'Hira', 'Kana', 'Hang', 'Bopo']);
const CJK_EXTRA = String.raw`\u{3000}[[\u{FF01}-\u{FF65}]&&[\p{P}\p{S}]]`;

/** Script codes that name no writing system: common, inherited, unknown, unwritten, symbols, and private use. */
const NOT_A_WRITING_SYSTEM = /^(Zyyy|Zinh|Zzzz|Zxxx|Zmth|Zsym|Zsye|Qa(a[a-z]|b[a-x]))$/;

/** At most two combining marks in a row: enough for any script's vowel signs, too few to stack marks over other text. */
const MAX_COMBINING_MARKS = 2;

/**
 * The Unicode scripts a writing system uses: most are one script, and
 * Japanese and Korean mix theirs with Han.
 */
const SCRIPTS_OF: Readonly<Record<string, readonly string[]>> = {
  Jpan: ['Hira', 'Kana', 'Hani'],
  Kore: ['Hang', 'Hani'],
  Hans: ['Hani'],
  Hant: ['Hani'],
};

/** The scripts a tag's messages are written in, or null when it names none that writes a language. */
export function scriptsOf(tag: string): string[] | null {
  const script = scriptOf(tag);
  if (!script || NOT_A_WRITING_SYSTEM.test(script)) return null;
  const scripts = [...(SCRIPTS_OF[script] ?? [script])];
  try {
    for (const name of scripts) new RegExp(`\\p{Script=${name}}`, 'u');
  } catch {
    return null;
  }
  return scripts;
}

/**
 * The characters a language's messages may use (§4 "Text"): the letters
 * and marks of its script, taken from its tag (`pt` is Latin, `sr`
 * Cyrillic, `sr-Latn` Latin, `zh-TW` Traditional Han), the punctuation
 * and digits that script shares with others (the Arabic comma, the
 * Devanagari danda, the kana length mark), and the shared punctuation.
 * Letters come from the script itself (`Script`), not from the characters
 * it merely shares (`Script_Extensions`), so a combining mark or a
 * modifier letter that looks like punctuation is not Latin. No more than
 * two combining marks follow one another. Languages in another script may
 * also use Latin letters, for product names and abbreviations, a word at a
 * time (`mixedScriptProblems`); Latin-script languages may not use letters
 * from other scripts, so a look-alike letter (Cyrillic `О` for Latin `O`)
 * fails the check. Null when the tag names no script Unicode knows, so a
 * new language works without a code change unless its script is unknown.
 * Pseudo-locales are made at build time and are not checked.
 */
export function scriptAllowlist(tag: string): RegExp | null {
  const scripts = scriptsOf(tag);
  if (!scripts) return null;
  const parts = new Set<string>();
  for (const name of [...scripts, 'Latn']) {
    if (name === 'Latn') {
      // Latin letters, without their full-width forms, which pass for other text in Han, kana and Hangul.
      parts.add(String.raw`[\p{Script=Latn}--[\u{FF00}-\u{FFEF}]]`);
      continue;
    }
    parts.add(`\\p{Script=${name}}`);
    parts.add(`[\\p{Script_Extensions=${name}}&&[\\p{P}\\p{Lm}\\p{Nd}]]`);
    if (!CJK_SCRIPTS.has(name)) parts.add(`[\\p{Script_Extensions=${name}}&&\\p{M}]`);
  }
  if (scripts.some(name => CJK_SCRIPTS.has(name))) parts.add(CJK_EXTRA);
  try {
    return new RegExp(`^(?![^]*\\p{M}{${MAX_COMBINING_MARKS + 1}})[${[...parts].join('')}${codePoints(SHARED_CHARACTERS)}]*$`, 'v');
  } catch {
    return null;
  }
}

/**
 * In a language written in another script than Latin, each word is in one
 * script: a Russian word with a Latin `a` in it, which looks the same, is
 * refused; a Latin name between Russian words is not. Han, kana and Hangul
 * are written without spaces, mixing Latin abbreviations into a run of
 * text, and are not checked word by word.
 */
export function mixedScriptProblems(tag: string, id: string, message: string): string[] {
  const scripts = scriptsOf(tag);
  if (!scripts || scripts.includes('Latn') || scripts.some(name => CJK_SCRIPTS.has(name))) return [];
  const mixed = (message.match(/[\p{L}\p{M}]+/gu) ?? []).find(word => /\p{Script=Latn}/u.test(word) && /[^\p{Script=Latn}\p{M}]/u.test(word));
  return mixed ? [`${tag}: ${id} mixes scripts in one word (${JSON.stringify(mixed)})`] : [];
}

function scriptProblems(tag: string, id: string, message: string, script: RegExp): string[] {
  if (script.test(message)) return [];
  const outside = [...message].find(character => !script.test(character)) ?? '';
  return [`${tag}: ${id} uses U+${outside.codePointAt(0)?.toString(16).toUpperCase().padStart(4, '0')}, outside the language's script allowlist`];
}

/** How much longer than its source a message may be: generous, and tighter for critical messages. */
export const LENGTH_CAP = {ratio: 2.5, slack: 10, criticalRatio: 2, criticalSlack: 10} as const;

function lengthProblems(tag: string, id: string, message: string, source: string, critical: boolean): string[] {
  const ratio = critical ? LENGTH_CAP.criticalRatio : LENGTH_CAP.ratio;
  const slack = critical ? LENGTH_CAP.criticalSlack : LENGTH_CAP.slack;
  const limit = Math.floor(source.length * ratio + slack);
  return message.length > limit ? [`${tag}: ${id} is ${message.length} characters, more than ${ratio} times its source plus ${slack} (${limit})`] : [];
}

/**
 * Every check CI runs on the catalogues:
 * - each full catalogue has exactly the source's ids, and an overrides-only
 *   catalogue no id the source lacks;
 * - every message parses as ICU MessageFormat, with the same arguments,
 *   tags and select values as the source;
 * - every message is NFC text without Cc, Cf, Co or Cn characters;
 * - every message keeps to its language's script allowlist, and is at most
 *   `LENGTH_CAP` longer than its source;
 * - every plural has each form its language needs (`requiredPluralForms`);
 * - every critical id exists once, and every non-source catalogue has a
 *   review record with accepted (or pending) reviewers and well-formed
 *   hashes.
 */
export function checkCatalogues(manifest: CatalogueManifest, catalogues: Record<string, Catalogue>, owners: readonly string[] = readCodeOwners()): string[] {
  const problems: string[] = [];
  const source = catalogues[manifest.source];
  if (!source) return [`the source catalogue ${manifest.source} is missing`];
  const critical = new Set(manifest.critical);
  const sourceScript = scriptAllowlist(manifest.source);
  if (!sourceScript) problems.push(`${manifest.source}: no script allowlist for this language`);
  const sourceSignatures = new Map<string, string>();
  for (const [id, message] of Object.entries(source)) {
    if (!/^[a-z][a-z0-9_]*(\.[a-z0-9_]+)+$/.test(id)) problems.push(`${manifest.source}: ${id} is not a stable, namespaced id (lower-case words joined by dots)`);
    problems.push(...textProblems(manifest.source, id, message));
    if (sourceScript) problems.push(...scriptProblems(manifest.source, id, message, sourceScript));
    try {
      const elements = parseMessage(message);
      sourceSignatures.set(id, signature(elements).join(' '));
      problems.push(...pluralProblems(manifest.source, id, elements));
    } catch (error) {
      problems.push(`${manifest.source}: ${id} does not parse as ICU MessageFormat (${(error as Error).message})`);
    }
  }
  for (const [tag, {firstDayOfWeek: day}] of Object.entries(manifest.catalogues)) {
    if (day !== undefined && !(Number.isInteger(day) && day >= 1 && day <= 7)) problems.push(`${tag}: firstDayOfWeek must be 1 (Monday) to 7 (Sunday)`);
  }
  for (const [tag, entry] of Object.entries(manifest.catalogues)) {
    if (tag === manifest.source) continue;
    const catalogue = catalogues[tag];
    if (!catalogue) { problems.push(`${tag}: the catalogue file is missing`); continue; }
    // A catalogue that holds only its differences shows its parent's text for the rest, which must be in its own script.
    if (entry.overridesOnly && entry.parent && entry.parent !== manifest.source && scriptOf(tag) !== scriptOf(entry.parent)) {
      problems.push(`${tag}: falls back to ${entry.parent}, written in another script (${scriptOf(tag) ?? 'none'}, not ${scriptOf(entry.parent) ?? 'none'})`);
    }
    for (const id of Object.keys(catalogue)) if (!(id in source)) problems.push(`${tag}: ${id} is not in the source catalogue`);
    if (!entry.overridesOnly) for (const id of Object.keys(source)) if (!(id in catalogue)) problems.push(`${tag}: ${id} is missing`);
    const script = scriptAllowlist(tag);
    if (!script) problems.push(`${tag}: no script allowlist for this language`);
    for (const [id, message] of Object.entries(catalogue)) {
      problems.push(...textProblems(tag, id, message));
      if (script) problems.push(...scriptProblems(tag, id, message, script), ...mixedScriptProblems(tag, id, message));
      const original = source[id];
      if (original !== undefined) problems.push(...lengthProblems(tag, id, message, original, critical.has(id)));
      let translated: string;
      try {
        const elements = parseMessage(message);
        translated = signature(elements).join(' ');
        problems.push(...pluralProblems(tag, id, elements));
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
      if (typeof review.reviewer !== 'string' || !(PENDING_REVIEW.test(review.reviewer) || reviewerAccepted(review.reviewer, owners))) {
        problems.push(`${tag}: the reviewer ${JSON.stringify(review.reviewer)} is not "${INDEPENDENT_AGENT_REVIEW}", a CODEOWNERS handle for the catalogues, or pending`);
      }
      if (typeof review.criticalReviewer !== 'string' || !(PENDING_REVIEW.test(review.criticalReviewer) || criticalReviewerAccepted(review.criticalReviewer, owners))) {
        problems.push(`${tag}: the critical reviewer ${JSON.stringify(review.criticalReviewer)} is not a CODEOWNERS handle for the catalogues, or pending`);
      }
      if (!SHA256.test(review.contentHash)) problems.push(`${tag}: the review record's content hash is not a SHA-256 hash`);
      if (!SHA256.test(review.criticalHash)) problems.push(`${tag}: the review record's critical hash is not a SHA-256 hash`);
    }
  }
  for (const id of manifest.critical) if (!(id in source)) problems.push(`critical: ${id} is not in the source catalogue`);
  if (new Set(manifest.critical).size !== manifest.critical.length) problems.push('critical: an id is listed twice');
  for (const tag of manifest.selectable) if (!manifest.catalogues[tag]) problems.push(`selectable: ${tag} is not a catalogue`);
  for (const tag of manifest.preview ?? []) {
    if (!manifest.catalogues[tag]) problems.push(`preview: ${tag} is not a catalogue`);
    else if (!manifest.selectable.includes(tag)) problems.push(`preview: ${tag} is not a language a member can choose`);
  }
  return problems;
}

// ---------------------------------------------------------------------------
// Glossaries (ADR 0042 §8): one per language, the product's words fixed.

/** A language's glossary: how it addresses the member, and the fixed translation of each product word. */
export type Glossary = {
  /** The language it serves, the file's name: `pt` serves `pt`, `pt-PT` and `pt-BR`. */
  language: string;
  /** Which variant it is written in, and anything a translator must know about it. */
  variant: string;
  /** How the language addresses the member (formal or informal, and how). */
  address: string;
  terms: {source: string; translation: string; note?: string}[];
};

export const GLOSSARY_DIR = 'glossary';

/**
 * The glossary a language shares with its variants: its language's
 * (`pt-PT` and `pt-BR` use `pt`), unless it is written in another script
 * than its language's likely one (`sr-Latn` has its own, apart from
 * Cyrillic `sr`).
 */
export function glossaryKey(tag: string): string {
  const language = tag.split('-')[0] ?? tag;
  const script = scriptOf(tag);
  return script === scriptOf(language) ? language : `${language}-${script ?? ''}`;
}

/** The glossary a catalogue is translated with: its own tag's, else the one it shares (`glossaryKey`). */
export function glossaryFor(tag: string, glossaries: Record<string, Glossary>): Glossary | undefined {
  return Object.hasOwn(glossaries, tag) ? glossaries[tag] : Object.hasOwn(glossaries, glossaryKey(tag)) ? glossaries[glossaryKey(tag)] : undefined;
}

export function readGlossaries(manifest: CatalogueManifest, dir = LOCALES_DIR): Record<string, Glossary> {
  const found: Record<string, Glossary> = {};
  for (const tag of Object.keys(manifest.catalogues)) {
    for (const name of [tag, glossaryKey(tag)]) {
      if (name in found) continue;
      let value: unknown;
      try {
        value = readJson(join(dir, GLOSSARY_DIR, `${name}.json`));
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') continue;
        throw error;
      }
      found[name] = value as Glossary;
    }
  }
  return found;
}

/**
 * Every translated catalogue has a glossary, and every glossary names its
 * language, its variant and how it addresses the member, and translates
 * each source word once.
 */
export function checkGlossaries(manifest: CatalogueManifest, glossaries: Record<string, Glossary>): string[] {
  const problems: string[] = [];
  for (const tag of Object.keys(manifest.catalogues)) {
    if (tag !== manifest.source && !glossaryFor(tag, glossaries)) problems.push(`${tag}: no glossary (${GLOSSARY_DIR}/${glossaryKey(tag)}.json)`);
  }
  for (const [name, glossary] of Object.entries(glossaries)) {
    const where = `${GLOSSARY_DIR}/${name}.json`;
    if (!glossary || typeof glossary !== 'object') { problems.push(`${where} is not an object`); continue; }
    if (glossary.language !== name) problems.push(`${where}: its language is ${JSON.stringify(glossary.language)}, not ${JSON.stringify(name)}`);
    for (const key of ['variant', 'address'] as const) {
      if (typeof glossary[key] !== 'string' || !glossary[key].trim()) problems.push(`${where}: no ${key}`);
    }
    if (!Array.isArray(glossary.terms) || glossary.terms.length === 0) { problems.push(`${where}: no terms`); continue; }
    const seen = new Set<string>();
    for (const [index, term] of glossary.terms.entries()) {
      if (!term || typeof term.source !== 'string' || !term.source.trim() || typeof term.translation !== 'string' || !term.translation.trim()) {
        problems.push(`${where}: term ${index + 1} needs a source and a translation`);
        continue;
      }
      if (term.note !== undefined && typeof term.note !== 'string') problems.push(`${where}: the note of ${JSON.stringify(term.source)} is not text`);
      const key = term.source.toLowerCase();
      if (seen.has(key)) problems.push(`${where}: ${JSON.stringify(term.source)} is listed twice`);
      seen.add(key);
    }
  }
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
