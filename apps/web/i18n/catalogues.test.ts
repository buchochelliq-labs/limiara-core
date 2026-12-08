import {describe, expect, it} from 'vitest';
import {
  type Catalogue,
  type CatalogueManifest,
  checkCatalogues,
  compileMessages,
  contentHash,
  languageReviewed,
  merged,
  readCatalogues,
  readManifest,
  reviewCovers,
} from './catalogues';

const manifest = readManifest();
const catalogues = readCatalogues(manifest);

/** A small manifest and catalogues to break on purpose. */
function fixture(pt: Catalogue, overrides: Catalogue = {}): {manifest: CatalogueManifest; catalogues: Record<string, Catalogue>} {
  const en: Catalogue = {
    'test.greeting': 'Hello, {name}',
    'test.count': '{count, plural, one {# record} other {# records}}',
    'test.part': '{part, select, morning {Good morning} other {Good evening}}',
    'test.link': 'Read <link>the guide</link>',
  };
  const review = {reviewer: 'pending agent review', contentHash: contentHash(pt), criticalReviewer: 'pending'};
  return {
    manifest: {
      source: 'en',
      catalogues: {en: {parent: null}, pt: {parent: 'en'}, 'pt-PT': {parent: 'pt', overridesOnly: true}},
      selectable: ['en', 'pt-PT'],
      critical: ['test.greeting'],
      reviews: {pt: review, 'pt-PT': {...review, contentHash: contentHash(overrides)}},
    },
    catalogues: {en, pt, 'pt-PT': overrides},
  };
}

const goodPortuguese: Catalogue = {
  'test.greeting': 'Olá, {name}',
  'test.count': '{count, plural, one {# registo} other {# registos}}',
  'test.part': '{part, select, morning {Bom dia} other {Boa noite}}',
  'test.link': 'Leia <link>o guia</link>',
};

describe('the shipped catalogues (ADR 0042 §3, §8)', () => {
  it('pass every check', () => {
    expect(checkCatalogues(manifest, catalogues)).toEqual([]);
  });

  it('give Portuguese for Portugal every English id', () => {
    const portugal = merged('pt-PT', manifest, catalogues);
    expect(Object.keys(portugal).sort()).toEqual(Object.keys(catalogues.en ?? {}).sort());
  });

  it('list every critical message in English', () => {
    expect(manifest.critical.length).toBeGreaterThan(0);
    for (const id of manifest.critical) expect(catalogues.en).toHaveProperty([id]);
  });

  it('record a reviewer and a hash for every translated catalogue', () => {
    for (const tag of ['pt', 'pt-PT']) {
      expect(manifest.reviews[tag]?.reviewer).toBeTruthy();
      expect(manifest.reviews[tag]?.contentHash).toMatch(/^sha256-[0-9a-f]{64}$/);
    }
  });
});

describe('the catalogue checks', () => {
  it('accept a complete, matching catalogue', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues(m, c)).toEqual([]);
  });

  it('fail on a missing id', () => {
    const {'test.link': _missing, ...rest} = goodPortuguese;
    const {manifest: m, catalogues: c} = fixture(rest);
    expect(checkCatalogues(m, c)).toEqual(['pt: test.link is missing']);
  });

  it('fail on an id the source lacks, in full and override catalogues', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.extra': 'A mais'}, {'test.other': 'Outro'});
    expect(checkCatalogues(m, c)).toEqual(['pt: test.extra is not in the source catalogue', 'pt-PT: test.other is not in the source catalogue']);
  });

  it('fail on a placeholder mismatch', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': 'Olá, {nome}'});
    expect(checkCatalogues(m, c)).toEqual(['pt: test.greeting takes [{nome}] but the source takes [{name}]']);
  });

  it('fail on a changed argument kind, select values or tag', () => {
    const {manifest: m, catalogues: c} = fixture({
      ...goodPortuguese,
      'test.count': '{count} registos',
      'test.part': '{part, select, morning {Bom dia} evening {Boa noite} other {Olá}}',
      'test.link': 'Leia <a>o guia</a>',
    });
    const problems = checkCatalogues(m, c);
    expect(problems).toHaveLength(3);
    expect(problems.join('\n')).toMatch(/test\.count takes \[\{count\}\]/);
    expect(problems.join('\n')).toMatch(/test\.part takes/);
    expect(problems.join('\n')).toMatch(/test\.link takes \[<a>\]/);
  });

  it('fail on a message that does not parse', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': 'Olá, {name'});
    expect(checkCatalogues(m, c)[0]).toMatch(/^pt: test\.greeting does not parse as ICU MessageFormat/);
  });

  it('fail on a select or plural without other', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.part': '{part, select, morning {Bom dia}}'});
    expect(checkCatalogues(m, c)[0]).toMatch(/test\.part does not parse/);
  });

  it('fail on text that is not NFC, or carries control, format, private-use or unassigned characters', () => {
    const decomposed = 'Olá, {name}';
    for (const [text, pattern] of [
      [decomposed, /not in Unicode normalisation form NFC/],
      ['Olá, {name}‮', /U\+202E/],
      ['Olá,​ {name}', /U\+200B/],
      ['Olá, {name}', /U\+E000/],
      ['Olá, {name}\u0007', /U\+0007/],
      ['Olá, {name}\u{E0080}', /U\+E0080/],
      [' Olá, {name}', /leading or trailing whitespace/],
    ] as const) {
      const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': text});
      expect(checkCatalogues(m, c).join('\n')).toMatch(pattern);
    }
  });

  it('fail on a critical id the source lacks', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues({...m, critical: ['test.gone']}, c)).toEqual(['critical: test.gone is not in the source catalogue']);
  });
});

describe('reviews (ADR 0042 §8)', () => {
  it('cover a catalogue only when reviewed at its current hash', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(reviewCovers('pt', m, c)).toBe(false);
    const reviewed = {...m, reviews: {...m.reviews, pt: {...m.reviews.pt!, reviewer: 'independent review agent'}, 'pt-PT': {...m.reviews['pt-PT']!, reviewer: 'independent review agent'}}};
    expect(reviewCovers('pt', reviewed, c)).toBe(true);
    expect(languageReviewed('pt-PT', reviewed, c)).toBe(true);
    const changed = {...c, pt: {...goodPortuguese, 'test.greeting': 'Olá outra vez, {name}'}};
    expect(reviewCovers('pt', reviewed, changed)).toBe(false);
    expect(languageReviewed('pt-PT', reviewed, changed)).toBe(false);
  });

  it('hash content, not key order', () => {
    expect(contentHash({b: '2', a: '1'})).toBe(contentHash({a: '1', b: '2'}));
    expect(contentHash({a: '1'})).not.toBe(contentHash({a: '2'}));
  });
});

describe('compilation through the FormatJS command-line tool', () => {
  it('compiles to syntax trees, and makes the pseudo-locales', () => {
    const source = {'test.greeting': 'Hello, {name}'};
    const compiled = compileMessages(source);
    expect(compiled['test.greeting']).toEqual([{type: 0, value: 'Hello, '}, {type: 1, value: 'name'}]);
    const accented = JSON.stringify(compileMessages(source, 'en-XA'));
    expect(accented).toContain('"value":"name"');
    expect(accented).not.toContain('Hello');
    expect(accented).toContain('[');
    const mirrored = JSON.stringify(compileMessages(source, 'en-XB'));
    expect(mirrored).not.toContain('Hello');
  }, 30_000);
});
