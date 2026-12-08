import {describe, expect, it} from 'vitest';
import {bestMatch, canonicalTag, directionOf, fallbackChain, formatLocaleFor, ownName, resolveLanguage} from './languages';

const shipped = ['en', 'pt', 'pt-PT'];

describe('which language (ADR 0042 §1)', () => {
  it('takes the member’s choice first', () => {
    expect(resolveLanguage({choice: 'pt-PT', preferred: ['en-GB'], workspaceDefault: 'en'}, shipped)).toBe('pt-PT');
  });

  it('then the browser’s languages, in order', () => {
    expect(resolveLanguage({preferred: ['fr-FR', 'pt-PT', 'en'], workspaceDefault: 'en'}, shipped)).toBe('pt-PT');
    expect(resolveLanguage({preferred: ['en-GB', 'pt-PT']}, shipped)).toBe('en');
  });

  it('then the workspace’s default, then English', () => {
    expect(resolveLanguage({preferred: ['fr', 'de'], workspaceDefault: 'pt-PT'}, shipped)).toBe('pt-PT');
    expect(resolveLanguage({preferred: ['fr', 'de']}, shipped)).toBe('en');
    expect(resolveLanguage({}, shipped)).toBe('en');
  });

  it('falls back along CLDR’s parents: pt-PT, then pt, then the next candidate', () => {
    expect(resolveLanguage({preferred: ['pt-PT']}, ['en', 'pt'])).toBe('pt');
    expect(resolveLanguage({preferred: ['pt-PT']}, ['en'])).toBe('en');
    expect(fallbackChain('pt-AO')).toEqual(['pt-AO', 'pt-PT', 'pt']);
    expect(fallbackChain('en-GB')).toEqual(['en-GB', 'en-001', 'en']);
    expect(bestMatch('pt-MZ', shipped)).toBe('pt-PT');
    expect(bestMatch('pt-BR', shipped)).toBe('pt');
  });

  it('gives the first candidate that matches, never mixing', () => {
    expect(resolveLanguage({preferred: ['fr', 'pt-BR', 'en']}, ['en', 'pt', 'pt-BR'])).toBe('pt-BR');
    expect(resolveLanguage({preferred: ['fr', 'pt-BR', 'en']}, shipped)).toBe('pt');
  });

  it('ignores a choice that is not shipped, and malformed or oversized tags', () => {
    expect(resolveLanguage({choice: 'fr', preferred: ['pt-PT']}, shipped)).toBe('pt-PT');
    expect(resolveLanguage({choice: 'not a tag', preferred: ['x'.repeat(100), 'pt-PT']}, shipped)).toBe('pt-PT');
    expect(canonicalTag('pt-pt-u-nu-arab-x-private')).toBe('pt-PT');
    expect(canonicalTag('')).toBeNull();
  });

  it('reads at most ten preferred languages', () => {
    expect(resolveLanguage({preferred: [...Array(10).fill('fr'), 'pt-PT']}, shipped)).toBe('en');
  });
});

describe('formats and direction (ADR 0042 §7)', () => {
  it('joins the language with the device’s region', () => {
    expect(formatLocaleFor('en', ['en-PT'])).toBe('en-PT');
    expect(formatLocaleFor('en', ['pt-PT', 'en'])).toBe('en-PT');
    expect(formatLocaleFor('pt-PT', ['en'])).toBe('pt-PT');
    expect(formatLocaleFor('pt', ['pt-BR'])).toBe('pt-BR');
    expect(formatLocaleFor('en', [])).toBe('en');
    expect(formatLocaleFor('en-XA', ['en-GB'], ['en-XA', 'ar-XB'])).toBe('en-GB');
    expect(formatLocaleFor('ar-XB', ['en-GB'], ['en-XA', 'ar-XB'])).toBe('en-GB');
  });

  it('is right to left for right-to-left languages only', () => {
    expect(directionOf('ar-XB')).toBe('rtl');
    expect(directionOf('he')).toBe('rtl');
    expect(directionOf('pt-PT')).toBe('ltr');
  });

  it('names each language in its own language', () => {
    expect(ownName('en')).toBe('English');
    expect(ownName('pt-PT')).toBe('Português (Portugal)');
  });
});

describe('any language, not only the shipped ones (ADR 0042 §1, §10)', () => {
  it('follows CLDR’s parent table for every language', () => {
    expect(fallbackChain('es-MX')).toEqual(['es-MX', 'es-419', 'es']);
    expect(fallbackChain('en-AU')).toEqual(['en-AU', 'en-001', 'en']);
    expect(fallbackChain('nb')).toEqual(['nb', 'no']);
    expect(fallbackChain('hi-Latn')).toEqual(['hi-Latn', 'en-IN', 'en-001', 'en']);
    expect(bestMatch('es-AR', ['en', 'es', 'es-419'])).toBe('es-419');
    expect(bestMatch('fr-CA', ['en', 'fr'])).toBe('fr');
  });

  it('never falls back across scripts', () => {
    expect(fallbackChain('zh-TW')).toEqual(['zh-TW', 'zh-Hant']);
    expect(fallbackChain('zh-Hant-MO')).toEqual(['zh-MO', 'zh-HK', 'zh-Hant']);
    expect(fallbackChain('sr-Latn-RS')).toEqual(['sr-Latn-RS', 'sr-Latn']);
    expect(bestMatch('zh-TW', ['en', 'zh'])).toBeNull();
    expect(bestMatch('zh-CN', ['en', 'zh'])).toBe('zh');
    expect(bestMatch('zh-HK', ['en', 'zh', 'zh-Hant'])).toBe('zh-Hant');
    expect(bestMatch('zh-Hant-TW', ['en', 'zh-TW'])).toBe('zh-TW');
    expect(bestMatch('sr-Latn', ['en', 'sr'])).toBeNull();
    expect(bestMatch('sr-RS', ['en', 'sr'])).toBe('sr');
  });

  it('takes the direction from the script, not a list of languages', () => {
    expect(directionOf('fa-IR')).toBe('rtl');
    expect(directionOf('ur')).toBe('rtl');
    expect(directionOf('ks-Deva')).toBe('ltr');
    expect(directionOf('az-Arab')).toBe('rtl');
    expect(directionOf('ja')).toBe('ltr');
  });
});

describe('hostile tags', () => {
  it('never read a parent from the object prototype', () => {
    for (const tag of ['constructor', '__proto__', 'hasOwnProperty', 'toString']) {
      expect(() => fallbackChain(tag), tag).not.toThrow();
      expect(fallbackChain(tag), tag).toEqual([tag]);
    }
  });
});
