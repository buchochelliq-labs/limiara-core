import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {describe, expect, it} from 'vitest';
import {
  type Catalogue,
  type CatalogueManifest,
  checkCatalogues,
  compileMessages,
  contentHash,
  criticalHash,
  duplicateKeys,
  languageReviewed,
  merged,
  parseMessage,
  pluralProblems,
  readCatalogue,
  readCatalogues,
  readCodeOwners,
  readManifest,
  previewLanguages,
  releaseProblems,
  requiredPluralForms,
  reviewCovers,
  scriptAllowlist,
} from './catalogues';

const manifest = readManifest();
const catalogues = readCatalogues(manifest);

const OWNERS = ['@n1ckyb'];

/** A small manifest and catalogues to break on purpose, with pending reviews at the current hashes. */
function fixture(pt: Catalogue, overrides: Catalogue = {}): {manifest: CatalogueManifest; catalogues: Record<string, Catalogue>} {
  const en: Catalogue = {
    'test.greeting': 'Hello, {name}',
    'test.count': '{count, plural, one {# record} other {# records}}',
    'test.part': '{part, select, morning {Good morning} other {Good evening}}',
    'test.link': 'Read <link>the guide</link>',
  };
  const manifest: CatalogueManifest = {
    source: 'en',
    catalogues: {en: {parent: null}, pt: {parent: 'en'}, 'pt-PT': {parent: 'pt', overridesOnly: true}},
    selectable: ['en', 'pt-PT'],
    critical: ['test.greeting', 'test.part'],
    reviews: {},
  };
  const catalogues = {en, pt, 'pt-PT': overrides};
  for (const tag of ['pt', 'pt-PT']) {
    manifest.reviews[tag] = {
      reviewer: 'pending agent review', contentHash: contentHash(tag, manifest, catalogues),
      criticalReviewer: 'pending CODEOWNERS review', criticalHash: criticalHash(tag, manifest, catalogues),
    };
  }
  return {manifest, catalogues};
}

/** The fixture with both reviews done at the current hashes. */
function reviewedFixture(pt: Catalogue, overrides: Catalogue = {}) {
  const {manifest, catalogues} = fixture(pt, overrides);
  for (const review of Object.values(manifest.reviews)) Object.assign(review, {reviewer: 'independent agent review', criticalReviewer: '@n1ckyb'});
  return {manifest, catalogues};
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

  it('tag the permission-denied and confirmation messages critical', () => {
    for (const id of ['drafts.settings.denied', 'devices.denied', 'devices.denied.title', 'devices.revoke.denied', 'shell.state.denied_title', 'shell.state.denied_help', 'drafts.settings.permission.title', 'device.delete.confirm', 'device.delete.confirm_unnamed']) {
      expect(manifest.critical).toContain(id);
    }
  });

  it('start the week on Monday in Portuguese, and leave English to its locale (§7)', () => {
    expect(manifest.catalogues.pt?.firstDayOfWeek).toBe(1);
    expect(manifest.catalogues['pt-PT']?.firstDayOfWeek).toBe(1);
    expect(manifest.catalogues.en).not.toHaveProperty('firstDayOfWeek');
  });

  it('refuse a first day of the week that is not Intl\'s 1 to 7', () => {
    for (const firstDayOfWeek of [0, 8, 1.5, '1']) {
      const changed = {...manifest, catalogues: {...manifest.catalogues, pt: {...manifest.catalogues.pt!, firstDayOfWeek: firstDayOfWeek as number}}};
      expect(checkCatalogues(changed, catalogues)).toEqual(['pt: firstDayOfWeek must be 1 (Monday) to 7 (Sunday)']);
    }
  });

  it('list every critical message in English', () => {
    expect(manifest.critical.length).toBeGreaterThan(0);
    for (const id of manifest.critical) expect(catalogues.en).toHaveProperty([id]);
  });

  it('record a reviewer and a hash for every translated catalogue', () => {
    for (const tag of ['pt', 'pt-PT']) {
      expect(manifest.reviews[tag]?.reviewer).toBeTruthy();
      expect(manifest.reviews[tag]?.contentHash).toMatch(/^sha256-[0-9a-f]{64}$/);
      expect(manifest.reviews[tag]?.criticalHash).toMatch(/^sha256-[0-9a-f]{64}$/);
    }
  });
});

describe('the catalogue checks', () => {
  it('accept a complete, matching catalogue', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues(m, c, OWNERS)).toEqual([]);
  });

  it('fail on a missing id', () => {
    const {'test.link': _missing, ...rest} = goodPortuguese;
    const {manifest: m, catalogues: c} = fixture(rest);
    expect(checkCatalogues(m, c, OWNERS)).toEqual(['pt: test.link is missing']);
  });

  it('fail on an id the source lacks, in full and override catalogues', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.extra': 'A mais'}, {'test.other': 'Outro'});
    expect(checkCatalogues(m, c, OWNERS)).toEqual(['pt: test.extra is not in the source catalogue', 'pt-PT: test.other is not in the source catalogue']);
  });

  it('fail on a placeholder mismatch', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': 'Olá, {nome}'});
    expect(checkCatalogues(m, c, OWNERS)).toEqual(['pt: test.greeting takes [{nome}] but the source takes [{name}]']);
  });

  it('fail on a changed argument kind, select values or tag', () => {
    const {manifest: m, catalogues: c} = fixture({
      ...goodPortuguese,
      'test.count': '{count} registos',
      'test.part': '{part, select, morning {Bom dia} evening {Boa noite} other {Olá}}',
      'test.link': 'Leia <a>o guia</a>',
    });
    const problems = checkCatalogues(m, c, OWNERS);
    expect(problems).toHaveLength(3);
    expect(problems.join('\n')).toMatch(/test\.count takes \[\{count\}\]/);
    expect(problems.join('\n')).toMatch(/test\.part takes/);
    expect(problems.join('\n')).toMatch(/test\.link takes \[<a>\]/);
  });

  it('fail on a message that does not parse', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': 'Olá, {name'});
    expect(checkCatalogues(m, c, OWNERS)[0]).toMatch(/^pt: test\.greeting does not parse as ICU MessageFormat/);
  });

  it('fail on a select or plural without other', () => {
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.part': '{part, select, morning {Bom dia}}'});
    expect(checkCatalogues(m, c, OWNERS)[0]).toMatch(/test\.part does not parse/);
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
      expect(checkCatalogues(m, c, OWNERS).join('\n')).toMatch(pattern);
    }
  });

  it('fail on a message much longer than its source, more tightly when critical', () => {
    const long = 'Olá, {name}' + ' e mais'.repeat(10);
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': long, 'test.link': 'Leia <link>o guia</link>' + ' sim'.repeat(20)});
    const problems = checkCatalogues(m, c, OWNERS);
    expect(problems).toEqual([
      `pt: test.greeting is ${long.length} characters, more than 2 times its source plus 10 (36)`,
      expect.stringMatching(/^pt: test\.link is \d+ characters, more than 2\.5 times its source plus 10 \(77\)$/),
    ]);
  });

  it('fail on a character outside the language\'s script', () => {
    for (const [text, code] of [['Olá, {name} ✓', '2713'], ['Оlá, {name}', '041E'], ['Olá, {name} 😀', '1F600']] as const) {
      const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.greeting': text});
      expect(checkCatalogues(m, c, OWNERS)).toEqual([`pt: test.greeting uses U+${code}, outside the language's script allowlist`]);
    }
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues({...m, catalogues: {...m.catalogues, qaa: {parent: 'en', overridesOnly: true}}, reviews: {...m.reviews, qaa: m.reviews.pt!}}, {...c, qaa: {}}, OWNERS))
      .toEqual(['qaa: no script allowlist for this language']);
  });

  it('take each language\'s script from its tag, for any language', () => {
    const allowed: [string, string][] = [
      ['ru', 'Сохранено в Limiara'], ['sr-Latn', 'Sačuvano'], ['el', 'Αποθηκεύτηκε'], ['ja', '保存しました。'], ['ko', '저장됨'],
      ['zh', '已保存'], ['zh-TW', '已儲存'], ['ar', 'تم الحفظ، ٣ سجلات'], ['he', 'נשמר'], ['hi', 'सहेजा गया'], ['th', 'บันทึกแล้ว'],
      ['de', '„Gespeichert“'], ['es', '¿Guardar?'], ['fr', '« Enregistré »'], ['pl', 'Zapisano 2 rekordy'], ['vi', 'Đã lưu'],
    ];
    for (const [tag, text] of allowed) expect(scriptAllowlist(tag)?.test(text), `${tag}: ${text}`).toBe(true);
    const refused: [string, string][] = [['pt', 'Оlá'], ['sr-Latn', 'Сачувано'], ['ru', 'Сохранено ✓'], ['ja', '저장됨'], ['zh', 'Привет']];
    for (const [tag, text] of refused) expect(scriptAllowlist(tag)?.test(text), `${tag}: ${text}`).toBe(false);
    expect(scriptAllowlist('qaa')).toBeNull();
  });

  it('take letters from the script itself, refusing stacked marks and look-alikes it only shares', () => {
    for (const [tag, text] of [
      ['pt', 'Excluir\u0301\u0301\u0301'], ['pt', 'x\u0301'], ['pt', 'Can\u02BCt'], ['pt', 'Elimina\u2E17r'], ['pt', 'Ola\u0363'],
      ['ja', '保存\u302A'], ['ja', 'ＡＤＭＩＮ'], ['ru', 'Удалить\u0301\u0301\u0301'], ['hi', 'सहेजा\u0901\u0901\u0901'],
    ] as const) expect(scriptAllowlist(tag)?.test(text), `${tag}: ${JSON.stringify(text)}`).toBe(false);
    for (const [tag, text] of [
      ['ja', 'ユーザー、保存しました！'], ['ar', 'تم الحفظ، ٣ سجلات؟'], ['ar', 'مُرْحَبًا'], ['hi', 'सहेजा गया।'], ['zh', '已保存。'], ['he', 'נִשְׁמַר'],
    ] as const) expect(scriptAllowlist(tag)?.test(text), `${tag}: ${JSON.stringify(text)}`).toBe(true);
  });

  it('refuse a word that mixes the language\'s script with Latin look-alikes', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    const russian = {...m, catalogues: {...m.catalogues, ru: {parent: 'en'}}, reviews: {...m.reviews, ru: m.reviews.pt!}};
    const ok = {'test.greeting': 'Привет, {name}, это Limiara', 'test.count': '{count, plural, one {# запись} few {# записи} many {# записей} other {# записи}}', 'test.part': '{part, select, morning {Доброе утро} other {Добрый вечер}}', 'test.link': 'Прочтите <link>руководство</link>'};
    expect(checkCatalogues(russian, {...c, ru: ok}, OWNERS)).toEqual([]);
    expect(checkCatalogues(russian, {...c, ru: {...ok, 'test.greeting': 'Привет, {name}, Удaлить'}}, OWNERS))
      .toEqual(['ru: test.greeting mixes scripts in one word ("Удaлить")']);
  });

  it('refuse scripts that are not a writing system', () => {
    for (const tag of ['en-Zyyy', 'pt-Zinh', 'en-Zzzz', 'en-Zmth', 'en-Qaaa']) expect(scriptAllowlist(tag), tag).toBeNull();
  });

  it('fail on a plural without a form its language needs', () => {
    // Polish whole counts never take `other` (it is for fractions), which ICU requires in every plural anyway.
    expect([...requiredPluralForms('pl', 'cardinal').keys()].sort()).toEqual(['few', 'many', 'one']);
    expect([...requiredPluralForms('ar', 'cardinal').keys()].sort()).toEqual(['few', 'many', 'one', 'other', 'two', 'zero']);
    expect([...requiredPluralForms('pt', 'cardinal').keys()].sort()).toEqual(['one', 'other']);
    expect([...requiredPluralForms('ja', 'cardinal').keys()]).toEqual(['other']);
    const polish = '{count, plural, one {# rekord} other {# rekordów}}';
    expect(pluralProblems('pl', 'test.count', parseMessage(polish))).toEqual([
      'pl: test.count has no many form for {count}, which this language uses for counts such as 0',
      'pl: test.count has no few form for {count}, which this language uses for counts such as 2',
    ]);
    expect(pluralProblems('pl', 'test.count', parseMessage('{count, plural, one {# rekord} few {# rekordy} many {# rekordów} other {# rekordu}}'))).toEqual([]);
    expect(pluralProblems('ja', 'test.count', parseMessage('{count, plural, other {#件}}'))).toEqual([]);
    expect(pluralProblems('en', 'test.place', parseMessage('{n, selectordinal, one {#st} other {#th}}'))).toEqual([
      'en: test.place has no two form for {n}, which this language uses for counts such as 2',
      'en: test.place has no few form for {n}, which this language uses for counts such as 3',
    ]);
    const {manifest: m, catalogues: c} = fixture({...goodPortuguese, 'test.count': '{count, plural, other {# registos}}'});
    expect(checkCatalogues(m, c, OWNERS)).toEqual(['pt: test.count has no one form for {count}, which this language uses for counts such as 0']);
  });

  it('fail on a critical id listed twice', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues({...m, critical: ['test.greeting', 'test.greeting']}, c, OWNERS)).toEqual(['critical: an id is listed twice']);
  });

  it('fail on a critical id the source lacks', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(checkCatalogues({...m, critical: ['test.gone']}, c, OWNERS)).toEqual(['critical: test.gone is not in the source catalogue']);
  });
});

describe('reviews (ADR 0042 §8)', () => {
  it('cover a catalogue only when both reviewers reviewed it at its current hashes', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    expect(reviewCovers('pt', m, c, OWNERS)).toBe(false);
    const reviewed = reviewedFixture(goodPortuguese);
    expect(reviewCovers('pt', reviewed.manifest, reviewed.catalogues, OWNERS)).toBe(true);
    expect(languageReviewed('pt-PT', reviewed.manifest, reviewed.catalogues, OWNERS)).toBe(true);
    const changed = {...reviewed.catalogues, pt: {...goodPortuguese, 'test.link': 'Leia <link>o manual</link>'}};
    expect(reviewCovers('pt', reviewed.manifest, changed, OWNERS)).toBe(false);
    expect(languageReviewed('pt-PT', reviewed.manifest, changed, OWNERS)).toBe(false);
  });

  it('need a CODEOWNERS reviewer of the critical messages', () => {
    const {manifest: m, catalogues: c} = reviewedFixture(goodPortuguese);
    m.reviews.pt!.criticalReviewer = 'pending CODEOWNERS review';
    expect(reviewCovers('pt', m, c, OWNERS)).toBe(false);
    m.reviews.pt!.criticalReviewer = 'independent agent review';
    expect(reviewCovers('pt', m, c, OWNERS)).toBe(false);
    m.reviews.pt!.criticalReviewer = '@n1ckyb';
    expect(reviewCovers('pt', m, c, OWNERS)).toBe(true);
    expect(reviewCovers('pt', m, c, [])).toBe(false);
  });

  it('bind the critical review to the critical messages and the critical list', () => {
    const {manifest: m, catalogues: c} = reviewedFixture(goodPortuguese);
    const recorded = m.reviews.pt!.criticalHash;
    expect(criticalHash('pt', {...m, critical: ['test.greeting']}, c)).not.toBe(recorded);
    expect(reviewCovers('pt', {...m, critical: ['test.greeting']}, c, OWNERS)).toBe(false);
    const content = m.reviews.pt!.contentHash;
    // Reviewing the content again does not review the critical messages again.
    const edited = {...c, pt: {...goodPortuguese, 'test.greeting': 'Olá de novo, {name}'}};
    const rereviewed = {...m, reviews: {...m.reviews, pt: {...m.reviews.pt!, contentHash: contentHash('pt', m, edited)}}};
    expect(rereviewed.reviews.pt.contentHash).not.toBe(content);
    expect(reviewCovers('pt', rereviewed, edited, OWNERS)).toBe(false);
  });

  it('hash the English source with each translation', () => {
    const {manifest: m, catalogues: c} = reviewedFixture(goodPortuguese);
    const sourceChanged = {...c, en: {...c.en, 'test.link': 'Open <link>the guide</link>'}};
    expect(contentHash('pt', m, sourceChanged)).not.toBe(m.reviews.pt!.contentHash);
    expect(reviewCovers('pt', m, sourceChanged, OWNERS)).toBe(false);
    const criticalSourceChanged = {...c, en: {...c.en, 'test.greeting': 'Hi, {name}'}};
    expect(criticalHash('pt', m, criticalSourceChanged)).not.toBe(m.reviews.pt!.criticalHash);
  });

  it('hash a regional catalogue as it merges along its chain', () => {
    const {manifest: m, catalogues: c} = reviewedFixture(goodPortuguese);
    // pt-PT holds no overrides, but what it shows changes with pt.
    const ptChanged = {...c, pt: {...goodPortuguese, 'test.link': 'Leia <link>o manual</link>'}};
    expect(contentHash('pt-PT', m, ptChanged)).not.toBe(m.reviews['pt-PT']!.contentHash);
    expect(reviewCovers('pt-PT', m, ptChanged, OWNERS)).toBe(false);
  });

  it('hash content, not key order', () => {
    const {manifest: m, catalogues: c} = fixture(goodPortuguese);
    const reordered = {...c, pt: Object.fromEntries(Object.entries(goodPortuguese).reverse())};
    expect(contentHash('pt', m, reordered)).toBe(contentHash('pt', m, c));
  });

  it('accept only the independent agent review, a CODEOWNERS handle or a pending review', () => {
    for (const reviewer of ['', 'TBD', 'none', 'someone', '@somebody-else']) {
      const {manifest: m, catalogues: c} = fixture(goodPortuguese);
      m.reviews.pt!.reviewer = reviewer;
      expect(checkCatalogues(m, c, OWNERS).join('\n')).toMatch(/pt: the reviewer .* is not "independent agent review"/);
      expect(reviewCovers('pt', m, c, OWNERS)).toBe(false);
    }
    for (const reviewer of ['independent agent review', '@n1ckyb', 'pending agent review']) {
      const {manifest: m, catalogues: c} = fixture(goodPortuguese);
      m.reviews.pt!.reviewer = reviewer;
      expect(checkCatalogues(m, c, OWNERS)).toEqual([]);
    }
    for (const reviewer of ['', 'TBD', 'none', 'independent agent review']) {
      const {manifest: m, catalogues: c} = fixture(goodPortuguese);
      m.reviews.pt!.criticalReviewer = reviewer;
      expect(checkCatalogues(m, c, OWNERS).join('\n')).toMatch(/pt: the critical reviewer .* is not a CODEOWNERS handle/);
    }
  });

  it('read the catalogue owners from CODEOWNERS', () => {
    expect(readCodeOwners()).toContain('@n1ckyb');
    const dir = mkdtempSync(join(tmpdir(), 'codeowners-'));
    try {
      writeFileSync(join(dir, 'CODEOWNERS'), '# owners\n* @everyone\n/apps/web/src/locales/ @a @b # catalogues\n');
      expect(readCodeOwners(join(dir, 'CODEOWNERS'))).toEqual(['@a', '@b']);
      expect(readCodeOwners(join(dir, 'missing'))).toEqual([]);
    } finally {
      rmSync(dir, {recursive: true, force: true});
    }
  });

  it('let a release build offer only reviewed languages, and no pseudo-locale', () => {
    const pending = fixture(goodPortuguese);
    const offered = {development: false, languages: ['en', 'pt', 'pt-PT'], pseudoLocales: [], selectable: ['en', 'pt-PT']};
    expect(releaseProblems(offered, pending.manifest, pending.catalogues, OWNERS)).toEqual([
      'the build offers pt, which is not reviewed as built',
      'the build offers pt-PT, which is not reviewed as built',
    ]);
    const reviewed = reviewedFixture(goodPortuguese);
    expect(releaseProblems(offered, reviewed.manifest, reviewed.catalogues, OWNERS)).toEqual([]);
    expect(releaseProblems({...offered, development: true, pseudoLocales: ['en-XA']}, reviewed.manifest, reviewed.catalogues, OWNERS))
      .toEqual(['the catalogues were built for development', 'the build offers the pseudo-locale en-XA']);
  });

  it('let a release build that asks for previews offer a language the manifest lists as one before its review, and nothing else unreviewed', () => {
    const {manifest, catalogues} = fixture(goodPortuguese);
    const offered = {development: false, languages: ['en', 'pt', 'pt-PT'], pseudoLocales: [], selectable: ['en', 'pt-PT'], previews: true};
    manifest.preview = ['pt-PT'];
    expect(releaseProblems(offered, manifest, catalogues, OWNERS)).toEqual([]);
    // A build that did not ask for previews (the App Store's) still refuses them.
    expect(releaseProblems({...offered, previews: false}, manifest, catalogues, OWNERS)).toEqual([
      'the build offers pt, which is not reviewed as built',
      'the build offers pt-PT, which is not reviewed as built',
    ]);
    expect(previewLanguages(manifest)).toEqual(['pt', 'pt-PT']);
    // A preview never lets in a pseudo-locale or a development build.
    expect(releaseProblems({...offered, development: true, pseudoLocales: ['en-XA']}, manifest, catalogues, OWNERS))
      .toEqual(['the catalogues were built for development', 'the build offers the pseudo-locale en-XA']);
    // A preview must be a catalogue a member can choose.
    manifest.preview = ['pt', 'fr'];
    expect(checkCatalogues(manifest, catalogues, OWNERS)).toEqual(expect.arrayContaining([
      'preview: pt is not a language a member can choose',
      'preview: fr is not a catalogue',
    ]));
  });
});

describe('catalogue files', () => {
  it('refuse repeated keys', () => {
    expect(duplicateKeys('{"a": "1", "b": {"a": "2"}, "c": ["a", "a"]}')).toEqual([]);
    expect(duplicateKeys('{"a": "1", "b": "2", "a": "3"}')).toEqual(['a']);
    expect(duplicateKeys('{"x": {"k": "1", "k\\u0022": "2", "k": "3"}}')).toEqual(['k']);
    const dir = mkdtempSync(join(tmpdir(), 'catalogue-'));
    try {
      writeFileSync(join(dir, 'pt.json'), '{\n  "test.greeting": "Olá, {name}",\n  "test.greeting": "Adeus, {name}"\n}\n');
      expect(() => readCatalogue('pt', dir)).toThrow(/repeats "test\.greeting"/);
    } finally {
      rmSync(dir, {recursive: true, force: true});
    }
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
