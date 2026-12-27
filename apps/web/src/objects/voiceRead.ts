// Reading a voice answer (ADR 0051 §3): the transcript the phone heard,
// turned into a value for one field of a guided create's step. This is
// plain, deterministic code: word matching, digits and dates, never a
// language model. A transcript that cannot be read for a field gives no
// value, and the field is left as it was for the member: nothing here
// guesses. Every value read is then shown in the field, editable, and
// checked as a typed one is.

import type {ObjectField} from './api';
import type {DraftValue} from './formValues';

/** The languages whose words are read: English and European Portuguese (ADR 0051). */
export type VoiceLanguage = 'en' | 'pt';

/** The language whose words a transcript is read in, or null for one whose words are not known here. */
export function voiceLanguage(language: string): VoiceLanguage | null {
  const base = language.toLowerCase().split('-')[0];
  return base === 'en' || base === 'pt' ? base : null;
}

/** Why a field was left as it was: each has its own message. */
export type Unread =
  /** §3 does not read this type: the member fills it in. */
  | 'not_read'
  /** A typed field, in a language whose words are not known here. */
  | 'language'
  | 'number'
  | 'date'
  /** A date and time field heard with a date but no time. */
  | 'time'
  | 'phone'
  | 'email'
  | 'boolean'
  /** No option's label matched well enough. */
  | 'option_none'
  /** Two options matched as well as each other. */
  | 'option_tie';

export type Reading = {ok: true; value: DraftValue} | {ok: false; reason: Unread};

export type ReadContext = {
  language: VoiceLanguage | null;
  /** The device's clock: a spoken date is read relative to it, in the device's time zone. */
  now: Date;
  /** Whether a numeric date such as 3/4 is day first, as the member's locale writes it. */
  dayFirst: boolean;
};

/** The field types a voice answer reads (ADR 0051 §3, with numbers and checkboxes). */
const READ: ReadonlySet<ObjectField['type']> = new Set(['text', 'long_text', 'number', 'currency', 'percent', 'phone', 'email', 'picklist', 'date', 'date_time', 'boolean']);

/** Whether a voice answer can fill a field of this type; the record's name is text. */
export function isVoiceRead(field: ObjectField | null): boolean {
  return field === null || READ.has(field.type);
}

const refuse = (reason: Unread): Reading => ({ok: false, reason});

/**
 * The value a transcript gives one field, as a form holds it, or why
 * there is none. `field` null is the record's own name.
 */
export function readVoiceValue(field: ObjectField | null, heard: string, context: ReadContext): Reading {
  const text = trimSeparators(heard);
  const type = field?.type ?? 'text';
  if (!READ.has(type)) return refuse('not_read');
  if (type === 'text' || type === 'long_text') return text ? {ok: true, value: text} : refuse('not_read');
  const language = context.language;
  if (!language) return refuse('language');
  switch (type) {
    case 'number':
    case 'percent':
    case 'currency': {
      const number = readNumber(text, language, type === 'currency');
      return number === null ? refuse('number') : {ok: true, value: number};
    }
    case 'phone': {
      const phone = readPhone(text, language);
      return phone === null ? refuse('phone') : {ok: true, value: phone};
    }
    case 'email': {
      const email = readEmail(text);
      return email === null ? refuse('email') : {ok: true, value: email};
    }
    case 'boolean': {
      const yes = readYesNo(text, language);
      return yes === null ? refuse('boolean') : {ok: true, value: yes};
    }
    case 'picklist': {
      const match = matchOption(field?.options ?? [], text);
      return match.ok ? {ok: true, value: match.value} : refuse(match.reason);
    }
    case 'date':
    case 'date_time': {
      const when = readWhen(text, language, context.now, context.dayFirst);
      if (!when || (!when.date && type === 'date')) return refuse('date');
      if (type === 'date') return {ok: true, value: isoDate(when.date as Ymd)};
      if (!when.time) return refuse(when.date ? 'time' : 'date');
      // A time alone is today's.
      return {ok: true, value: `${isoDate(when.date ?? today(context.now))}T${pad(when.time.hour)}:${pad(when.time.minute)}`};
    }
    default:
      return refuse('not_read');
  }
}

/** The transcript without the separators a recogniser puts around it. */
function trimSeparators(text: string): string {
  return text.trim().replace(/^[\s,;:]+|[\s,;:]+$/g, '').trim();
}

// ---------------------------------------------------------------------------
// Words

/** Lower case, without accents: "Amanhã" is "amanha", "Terça" is "terca". */
export function fold(text: string): string {
  return text.normalize('NFD').replace(/\p{M}+/gu, '').toLowerCase();
}

/**
 * The words of a transcript, folded, with punctuation around them removed:
 * "às 10h30, amanhã." gives as, 10h30, amanha. Words joined by hyphens are
 * split ("terça-feira", "twenty-five"), unless they hold digits (a date).
 */
export function words(text: string): string[] {
  const spaced = fold(text)
    .replace(/\b([ap])\.\s?m\b\.?/g, '$1m')
    .replace(/['’]/g, '')
    .replace(/[€$£%º°ª]/g, symbol => ` ${symbol === 'º' || symbol === '°' || symbol === 'ª' ? '' : symbol} `)
    // A space between thousands: "1 250" is one number.
    .replace(/(\d) (?=\d{3}(?!\d))/g, '$1');
  const result: string[] = [];
  for (const raw of spaced.split(/\s+/)) {
    const word = raw.replace(/^[^\p{L}\p{N}€$£%+@]+|[^\p{L}\p{N}€$£%]+$/gu, '');
    if (!word) continue;
    if (/\d/.test(word)) result.push(word);
    else result.push(...word.split('-').filter(Boolean));
  }
  return result;
}

const SMALL: Record<VoiceLanguage, Record<string, number>> = {
  en: {
    zero: 0, one: 1, two: 2, three: 3, four: 4, five: 5, six: 6, seven: 7, eight: 8, nine: 9, ten: 10,
    eleven: 11, twelve: 12, thirteen: 13, fourteen: 14, fifteen: 15, sixteen: 16, seventeen: 17, eighteen: 18, nineteen: 19,
    twenty: 20, thirty: 30, forty: 40, fifty: 50, sixty: 60, seventy: 70, eighty: 80, ninety: 90,
  },
  pt: {
    zero: 0, um: 1, uma: 1, dois: 2, duas: 2, tres: 3, quatro: 4, cinco: 5, seis: 6, sete: 7, oito: 8, nove: 9, dez: 10,
    onze: 11, doze: 12, treze: 13, catorze: 14, quatorze: 14, quinze: 15, dezasseis: 16, dezesseis: 16, dezassete: 17, dezessete: 17,
    dezoito: 18, dezanove: 19, dezenove: 19, vinte: 20, trinta: 30, quarenta: 40, cinquenta: 50, sessenta: 60, setenta: 70, oitenta: 80, noventa: 90,
    cem: 100, cento: 100, duzentos: 200, duzentas: 200, trezentos: 300, trezentas: 300, quatrocentos: 400, quatrocentas: 400,
    quinhentos: 500, quinhentas: 500, seiscentos: 600, seiscentas: 600, setecentos: 700, setecentas: 700, oitocentos: 800, oitocentas: 800,
    novecentos: 900, novecentas: 900,
  },
};
const SCALE: Record<VoiceLanguage, Record<string, number>> = {
  en: {hundred: 100, thousand: 1000, million: 1_000_000},
  pt: {mil: 1000, milhao: 1_000_000, milhoes: 1_000_000},
};
const AND: Record<VoiceLanguage, string> = {en: 'and', pt: 'e'};

/** A digit's word, 0 to 9, or undefined. */
function digitWord(word: string, language: VoiceLanguage): number | undefined {
  const value = SMALL[language][word];
  return value !== undefined && value <= 9 ? value : undefined;
}

/** The place the next smaller number may fill after `value`: twenty takes a unit, a hundred takes up to 99. */
function placeAfter(value: number): number {
  if (value >= 100) return value % 100 === 0 ? 100 : 1;
  if (value >= 20) return value % 10 === 0 ? 10 : 1;
  return 1;
}

/**
 * A whole number said in words or digits, such as "twenty five", "mil e
 * duzentos" or "12": null for words that are not one number in order
 * ("five twenty", "um dois").
 */
export function readCardinal(list: readonly string[], language: VoiceLanguage): number | null {
  let total = 0;
  let current = 0;
  let limit = Infinity;
  let scaleLimit = Infinity;
  let any = false;
  let joined = false;
  for (const word of list) {
    if (word === AND[language]) {
      if (!any || joined) return null;
      joined = true;
      continue;
    }
    const small = /^\d+$/.test(word) ? Number(word) : SMALL[language][word];
    const scale = SCALE[language][word];
    if (small !== undefined) {
      if (small >= limit || (small === 0 && any)) return null;
      current += small;
      limit = placeAfter(small);
      any = true;
    } else if (scale === 100) {
      if (current >= 100) return null;
      current = (current || 1) * 100;
      limit = 100;
      any = true;
    } else if (scale !== undefined) {
      if (scale >= scaleLimit || current >= 1000) return null;
      total += (current || 1) * scale;
      current = 0;
      limit = Infinity;
      scaleLimit = scale;
      any = true;
    } else {
      return null;
    }
    joined = false;
  }
  if (!any || joined) return null;
  return total + current;
}

/** The longest run of words from `start` that reads as one number, at most `max` words. */
function cardinalAt(list: readonly string[], start: number, language: VoiceLanguage, max = 8): {value: number; length: number} | null {
  for (let length = Math.min(max, list.length - start); length > 0; length -= 1) {
    const value = readCardinal(list.slice(start, start + length), language);
    if (value !== null) return {value, length};
  }
  return null;
}

// ---------------------------------------------------------------------------
// Numbers and money

const CURRENCY_WORDS = new Set(['€', '$', '£', 'eur', 'euro', 'euros', 'dollar', 'dollars', 'pound', 'pounds', 'libra', 'libras', 'usd', 'gbp']);
const CENT_WORDS = new Set(['cent', 'cents', 'centimo', 'centimos', 'pence', 'penny']);
const PERCENT_WORDS = ['%', 'percent', 'porcento'];
const MINUS = new Set(['minus', 'menos', 'negative', 'negativo']);
const POINT: Record<VoiceLanguage, string> = {en: 'point', pt: 'virgula'};

/** A number written with digits, as the language writes it: 1,250.5 in English, 1.250,5 or 12,5 in Portuguese. */
function writtenNumber(word: string, language: VoiceLanguage): string | null {
  if (language === 'en') {
    if (/^\d{1,3}(,\d{3})+(\.\d+)?$/.test(word)) return word.replace(/,/g, '');
    if (/^\d+(\.\d+)?$/.test(word)) return word;
    return /^\.\d+$/.test(word) ? `0${word}` : null;
  }
  if (/^\d{1,3}(\.\d{3})+(,\d+)?$/.test(word)) return word.replace(/\./g, '').replace(',', '.');
  if (/^\d+(,\d+)?$/.test(word)) return word.replace(',', '.');
  return null;
}

/** Digits after a decimal point, said one by one ("five", "zero cinco") or as one number ("vinte e cinco"). */
function decimals(list: readonly string[], language: VoiceLanguage): string | null {
  if (list.length === 0) return null;
  if (list.every(word => /^\d+$/.test(word) || digitWord(word, language) !== undefined)) {
    return list.map(word => /^\d+$/.test(word) ? word : String(digitWord(word, language))).join('');
  }
  const value = readCardinal(list, language);
  return value === null ? null : String(value);
}

/** A number said in words or digits, with its decimal part: "12.5", or null. */
function numberOf(list: readonly string[], language: VoiceLanguage): string | null {
  if (list.length === 1) {
    const written = writtenNumber(list[0] ?? '', language);
    if (written !== null) return written;
  }
  const point = list.indexOf(POINT[language]);
  if (point >= 0) {
    const whole = point === 0 ? 0 : readCardinal(list.slice(0, point), language);
    const part = decimals(list.slice(point + 1), language);
    return whole === null || part === null ? null : `${whole}.${part}`;
  }
  const whole = readCardinal(list, language);
  return whole === null ? null : String(whole);
}

/** Drops trailing zeros of a decimal part: "12.50" is "12.5", "3.0" is "3". */
function tidy(number: string): string {
  if (!number.includes('.')) return number.replace(/^0+(?=\d)/, '');
  const [whole = '0', part = ''] = number.split('.');
  const kept = part.replace(/0+$/, '');
  const integer = whole.replace(/^0+(?=\d)/, '');
  return kept ? `${integer}.${kept}` : integer;
}

/**
 * A written number's minus sign and leading decimal point as words that
 * keep them, since `words` drops the marks around a word: "-12,5" is
 * "minus 12,5", ".5" is "0.5" in English and ",5" is "0,5" in Portuguese.
 * Null when a mark would otherwise be dropped or read as another number
 * (".5" in Portuguese, "12 - 5", "-€12"): the value's sign and size never change.
 */
function signsAndPoints(text: string, language: VoiceLanguage): string | null {
  const point = language === 'en' ? '.' : ',';
  const other = language === 'en' ? ',' : '.';
  let result = text.trim().replace(/[\u2212\u2013]/g, '-');
  // A minus in front of digits or of a leading point; hyphens inside words ("twenty-five") stay.
  result = result.replace(/(^|\s)-(?=\d|[.,]\d)/g, '$1minus ');
  // A leading decimal point.
  result = result.replace(new RegExp(`(^|\\s)\\${point}(?=\\d)`, 'g'), (_match, before: string) => `${before}0${point}`);
  // Any minus left that is not inside a word, or a point before digits with none in front, would be lost.
  if (/(^|[^\p{L}])-|-($|[^\p{L}])/u.test(result)) return null;
  if (new RegExp(`(^|[^\\d])[\\${point}\\${other}]\\d`).test(result)) return null;
  return result;
}

/**
 * A spoken number as a number field holds it, such as "12.5" from "doze
 * vírgula cinco" or "12,5": null when the words are not one number. Money
 * may be said with its unit and cents ("doze euros e cinquenta"); it keeps
 * at most two decimals.
 */
export function readNumber(text: string, language: VoiceLanguage, money = false): string | null {
  const marked = signsAndPoints(text, language);
  if (marked === null) return null;
  const said = words(marked).filter(word => !PERCENT_WORDS.includes(word));
  // "Por cento" and "per cent" are two words.
  let list = said.filter((word, index) => !(word === 'por' && said[index + 1] === 'cento') && !(word === 'cento' && said[index - 1] === 'por') && !(word === 'per' && said[index + 1] === 'cent') && !(word === 'cent' && said[index - 1] === 'per'));
  let negative = false;
  if (list[0] !== undefined && MINUS.has(list[0])) {
    negative = true;
    list = list.slice(1);
  }
  const unit = list.findIndex(word => CURRENCY_WORDS.has(word));
  let value: string | null;
  if (unit >= 0) {
    const before = list.slice(0, unit);
    let after = list.slice(unit + 1);
    // "€ 12" or "12 €": the unit on either side.
    if (before.length === 0) {
      value = numberOf(after, language);
    } else {
      const whole = numberOf(before, language);
      if (after[0] === AND[language]) after = after.slice(1);
      if (after.length > 0 && CENT_WORDS.has(after[after.length - 1] ?? '')) after = after.slice(0, -1);
      if (whole === null || whole.includes('.') && after.length > 0) value = null;
      else if (after.length === 0) value = whole;
      else {
        const cents = readCardinal(after, language);
        value = cents === null || cents > 99 ? null : `${whole}.${String(cents).padStart(2, '0')}`;
      }
    }
  } else {
    value = numberOf(list, language);
  }
  if (value === null || !/^\d+(\.\d+)?$/.test(value)) return null;
  const tidied = tidy(value);
  if (money && (tidied.split('.')[1] ?? '').length > 2) return null;
  return negative && tidied !== '0' ? `-${tidied}` : tidied;
}

// ---------------------------------------------------------------------------
// Phone and email

const PLUS = new Set(['+', 'plus', 'mais']);
const DOUBLE: Record<string, number> = {double: 2, triple: 3};

/**
 * Spoken digits as a phone number: "nove um dois, três quatro cinco",
 * "912 345 678", "mais três cinco um…" and "double five" in English. Null
 * when a word is not a digit or a number, or fewer than three digits are
 * heard; the number is then checked as a typed one is.
 */
export function readPhone(text: string, language: VoiceLanguage): string | null {
  const list = words(text.replace(/\+/g, ' plus '));
  let digits = '';
  let plus = false;
  for (let index = 0; index < list.length;) {
    const word = list[index] ?? '';
    if (PLUS.has(word) && digits === '' && !plus) { plus = true; index += 1; continue; }
    if (/^\d+$/.test(word)) { digits += word; index += 1; continue; }
    if (language === 'en' && word === 'oh') { digits += '0'; index += 1; continue; }
    const times = language === 'en' ? DOUBLE[word] : undefined;
    if (times !== undefined) {
      const next = list[index + 1] ?? '';
      const digit = /^\d$/.test(next) ? Number(next) : next === 'oh' ? 0 : digitWord(next, language);
      if (digit === undefined) return null;
      digits += String(digit).repeat(times);
      index += 2;
      continue;
    }
    // A number said as one ("novecentos e doze", "thirty four"), as long as it stays one number.
    const run = cardinalAt(list, index, language, 6);
    if (!run) return null;
    digits += String(run.value);
    index += run.length;
  }
  if (digits.length < 3 || digits.length > 15) return null;
  return plus ? `+${digits}` : digits;
}

const EMAIL_WORDS: Record<string, string> = {
  '@': '@', at: '@', arroba: '@',
  dot: '.', ponto: '.',
  underscore: '_', sublinhado: '_',
  dash: '-', hyphen: '-', hifen: '-', traco: '-',
};

/**
 * An email address said aloud: "ana arroba exemplo ponto pt" or "ana at
 * example dot com", in either language, as recognisers often write it
 * already ("ana@exemplo.pt"). Null unless it is one address.
 */
export function readEmail(text: string): string | null {
  const parts = fold(text).trim().replace(/[.,;]+$/, '').split(/\s+/).filter(Boolean);
  const joined = parts.map(part => EMAIL_WORDS[part] ?? part).join('');
  if (!/^[a-z0-9._%+-]+@[a-z0-9-]+(\.[a-z0-9-]+)*\.[a-z]{2,}$/.test(joined)) return null;
  if (joined.includes('..') || joined.startsWith('.') || joined.includes('.@') || joined.includes('@.')) return null;
  return joined;
}

// ---------------------------------------------------------------------------
// Yes and no

const YES: Record<VoiceLanguage, ReadonlySet<string>> = {
  en: new Set(['yes', 'yeah', 'yep', 'true', 'ticked', 'checked', 'on']),
  pt: new Set(['sim', 'verdadeiro', 'ligado', 'marcado', 'ativo']),
};
const NO: Record<VoiceLanguage, ReadonlySet<string>> = {
  en: new Set(['no', 'nope', 'false', 'unticked', 'unchecked', 'off']),
  pt: new Set(['nao', 'falso', 'desligado', 'desmarcado', 'inativo']),
};

/** Yes or no for a checkbox: one word that says it, or null. */
export function readYesNo(text: string, language: VoiceLanguage): boolean | null {
  const list = words(text);
  if (list.length !== 1) return null;
  const word = list[0] ?? '';
  if (YES[language].has(word)) return true;
  if (NO[language].has(word)) return false;
  return null;
}

// ---------------------------------------------------------------------------
// Picklists

/** Whether `needle` appears in `haystack` as whole words in a row. */
function containsRun(haystack: readonly string[], needle: readonly string[]): boolean {
  if (needle.length === 0 || needle.length > haystack.length) return false;
  for (let start = 0; start + needle.length <= haystack.length; start += 1) {
    if (needle.every((word, offset) => haystack[start + offset] === word)) return true;
  }
  return false;
}

/**
 * The option whose label, in the member's language, best matches what was
 * said: the label said exactly, then a label said within the words (the
 * longest), then a label that holds all that was said. None when nothing
 * matches, and none when two match as well as each other.
 */
export function matchOption(options: ObjectField['options'], text: string): {ok: true; value: string} | {ok: false; reason: 'option_none' | 'option_tie'} {
  const heard = words(text);
  if (heard.length === 0) return {ok: false, reason: 'option_none'};
  let best = 0;
  let found: string[] = [];
  for (const option of options.filter(item => item.active)) {
    const label = words(option.label);
    let score = 0;
    if (label.length === heard.length && label.every((word, index) => heard[index] === word)) score = 3000;
    else if (containsRun(heard, label)) score = 2000 + label.length;
    else if (containsRun(label, heard)) score = 1000;
    if (score === 0) continue;
    if (score > best) { best = score; found = [option.value]; } else if (score === best) found.push(option.value);
  }
  if (found.length === 0) return {ok: false, reason: 'option_none'};
  if (found.length > 1) return {ok: false, reason: 'option_tie'};
  return {ok: true, value: found[0] ?? ''};
}

// ---------------------------------------------------------------------------
// Dates and times

export type Ymd = {year: number; month: number; day: number};
export type Hm = {hour: number; minute: number};

const pad = (value: number) => String(value).padStart(2, '0');
const isoDate = ({year, month, day}: Ymd) => `${String(year).padStart(4, '0')}-${pad(month)}-${pad(day)}`;
const today = (now: Date): Ymd => ({year: now.getFullYear(), month: now.getMonth() + 1, day: now.getDate()});

/** A day `days` after `from`, in the device's calendar. */
function addDays(from: Ymd, days: number): Ymd {
  const date = new Date(from.year, from.month - 1, from.day + days);
  return {year: date.getFullYear(), month: date.getMonth() + 1, day: date.getDate()};
}

/** The date, when it exists: 31 February does not. */
function realDate(year: number, month: number, day: number): Ymd | null {
  if (month < 1 || month > 12 || day < 1 || day > 31) return null;
  const date = new Date(year, month - 1, day);
  return date.getFullYear() === year && date.getMonth() === month - 1 && date.getDate() === day ? {year, month, day} : null;
}

const MONTHS: Record<VoiceLanguage, readonly string[]> = {
  en: ['january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october', 'november', 'december'],
  pt: ['janeiro', 'fevereiro', 'marco', 'abril', 'maio', 'junho', 'julho', 'agosto', 'setembro', 'outubro', 'novembro', 'dezembro'],
};
/** Weekdays from Sunday, as Date.getDay counts them. */
const WEEKDAYS: Record<VoiceLanguage, readonly string[]> = {
  en: ['sunday', 'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday'],
  pt: ['domingo', 'segunda', 'terca', 'quarta', 'quinta', 'sexta', 'sabado'],
};
const ORDINALS: Record<string, number> = {
  first: 1, second: 2, third: 3, fourth: 4, fifth: 5, sixth: 6, seventh: 7, eighth: 8, ninth: 9, tenth: 10,
  eleventh: 11, twelfth: 12, thirteenth: 13, fourteenth: 14, fifteenth: 15, sixteenth: 16, seventeenth: 17, eighteenth: 18, nineteenth: 19,
  twentieth: 20, thirtieth: 30,
};
/** Words that only join a date or time together: "on", "the", "na", "de". */
const FILLER: Record<VoiceLanguage, ReadonlySet<string>> = {
  en: new Set(['on', 'the', 'of', 'this', 'next', 'coming', 'for', 'by']),
  pt: new Set(['na', 'no', 'a', 'o', 'ao', 'de', 'do', 'da', 'proxima', 'proximo', 'esta', 'este', 'nesta', 'neste', 'para', 'feira', 'dia', 'em']),
};
/** Words that start a time: "at ten", "às dez", "pelas três". */
const AT: Record<VoiceLanguage, ReadonlySet<string>> = {
  en: new Set(['at', 'around']),
  pt: new Set(['as', 'a', 'pelas', 'pela']),
};

type Found = {length: number; date?: Ymd; time?: Hm; explicit?: boolean; meridiem?: 'am' | 'pm'};

/** A day of the month said as 22, 22nd, "twenty second", "primeiro" or "vinte e dois". */
function dayAt(list: readonly string[], start: number, language: VoiceLanguage): {value: number; length: number} | null {
  const word = list[start] ?? '';
  const suffixed = /^(\d{1,2})(st|nd|rd|th|o)?$/.exec(word);
  if (suffixed) return {value: Number(suffixed[1]), length: 1};
  if (language === 'en') {
    const tens = word === 'twenty' ? 20 : word === 'thirty' ? 30 : 0;
    const unit = ORDINALS[list[start + 1] ?? ''];
    if (tens && unit !== undefined && unit <= 9) return {value: tens + unit, length: 2};
    if (ORDINALS[word] !== undefined) return {value: ORDINALS[word], length: 1};
  } else if (word === 'primeiro') {
    return {value: 1, length: 1};
  }
  const run = cardinalAt(list, start, language, 3);
  return run && run.value >= 1 && run.value <= 31 ? run : null;
}

/** A year said as 2027 or in words ("dois mil e vinte e sete"), from 1900 to 2199. */
function yearAt(list: readonly string[], start: number, language: VoiceLanguage): {value: number; length: number} | null {
  const word = list[start] ?? '';
  if (/^\d{4}$/.test(word)) return {value: Number(word), length: 1};
  const run = cardinalAt(list, start, language, 7);
  return run && run.value >= 1900 && run.value <= 2199 ? run : null;
}

const monthAt = (list: readonly string[], start: number, language: VoiceLanguage) => MONTHS[language].indexOf(list[start] ?? '') + 1;

/** A date said at `start`, or null. */
function dateAt(list: readonly string[], start: number, language: VoiceLanguage, now: Date, dayFirst: boolean): Found | null {
  const word = list[start] ?? '';
  const from = today(now);
  const relative: Record<VoiceLanguage, [readonly string[], number][]> = {
    en: [[['day', 'after', 'tomorrow'], 2], [['day', 'before', 'yesterday'], -2], [['today'], 0], [['tomorrow'], 1], [['yesterday'], -1]],
    pt: [[['depois', 'de', 'amanha'], 2], [['anteontem'], -2], [['hoje'], 0], [['amanha'], 1], [['ontem'], -1]],
  };
  for (const [phrase, days] of relative[language]) {
    if (phrase.every((part, offset) => list[start + offset] === part)) return {length: phrase.length, date: addDays(from, days)};
  }
  // In three days, daqui a uma semana, em dois dias.
  const lead = language === 'en'
    ? (word === 'in' ? 1 : 0)
    : (word === 'daqui' && list[start + 1] === 'a' ? 2 : word === 'em' ? 1 : word === 'dentro' && list[start + 1] === 'de' ? 2 : 0);
  if (lead) {
    const count = language === 'en' && list[start + lead] === 'a' ? {value: 1, length: 1} : cardinalAt(list, start + lead, language, 4);
    const unit = count ? list[start + lead + count.length] ?? '' : '';
    const days = /^(day|days|dia|dias)$/.test(unit) ? 1 : /^(week|weeks|semana|semanas)$/.test(unit) ? 7 : 0;
    if (count && days) return {length: lead + count.length + 1, date: addDays(from, count.value * days)};
  }
  const weekday = WEEKDAYS[language].indexOf(word);
  if (weekday >= 0) {
    // The first such day after today: on a Tuesday, "Tuesday" is next week's.
    const ahead = ((weekday - now.getDay() + 7) % 7) || 7;
    return {length: 1, date: addDays(from, ahead)};
  }
  // Written dates: 2027-01-05, 5/1, 5/1/2027.
  const iso = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(word);
  if (iso) {
    const date = realDate(Number(iso[1]), Number(iso[2]), Number(iso[3]));
    return date ? {length: 1, date} : null;
  }
  const numeric = /^(\d{1,2})[/-](\d{1,2})(?:[/-](\d{4}|\d{2}))?$/.exec(word) ?? /^(\d{1,2})\.(\d{1,2})\.(\d{4})$/.exec(word);
  if (numeric) {
    const [first, second] = [Number(numeric[1]), Number(numeric[2])];
    const year = numeric[3] ? (numeric[3].length === 2 ? 2000 + Number(numeric[3]) : Number(numeric[3])) : from.year;
    const date = dayFirst ? realDate(year, second, first) : realDate(year, first, second);
    return date ? {length: 1, date} : null;
  }
  // December 22nd (2027): the month first.
  const leading = monthAt(list, start, language);
  if (leading) {
    const day = dayAt(list, start + 1, language);
    if (!day) return null;
    let length = 1 + day.length;
    const year = yearAt(list, start + length, language);
    if (year) length += year.length;
    const date = realDate(year?.value ?? from.year, leading, day.value);
    return date ? {length, date} : null;
  }
  // 22 (of) December (2027), "dia 5", "the 5th".
  const day = dayAt(list, start, language);
  if (day) {
    let length = day.length;
    if (list[start + length] === 'of' || list[start + length] === 'de') length += 1;
    const month = monthAt(list, start + length, language);
    if (month) {
      length += 1;
      const joiner = list[start + length] === 'de' || list[start + length] === 'of' ? 1 : 0;
      const year = yearAt(list, start + length + joiner, language);
      if (year) length += joiner + year.length;
      const date = realDate(year?.value ?? from.year, month, day.value);
      return date ? {length, date} : null;
    }
    // A day alone, after "dia" or "the", is the next such day from today.
    const before = list[start - 1];
    const ordinal = language === 'en' ? /^\d{1,2}(st|nd|rd|th)$/.test(list[start] ?? '') || ORDINALS[list[start] ?? ''] !== undefined || day.length === 2 : true;
    if ((language === 'pt' && before === 'dia') || (language === 'en' && before === 'the' && ordinal)) {
      for (let months = 0; months < 3; months += 1) {
        const target = new Date(from.year, from.month - 1 + months, 1);
        const date = realDate(target.getFullYear(), target.getMonth() + 1, day.value);
        if (date && isoDate(date) >= isoDate(from)) return {length: day.length, date};
      }
    }
  }
  return null;
}

/** A time written with digits: 10:30, 10h30, 15h, 10.30 and 3pm. */
function writtenTime(word: string): Found | null {
  const clock = /^(\d{1,2})(?::|h|\.)(\d{2})(am|pm)?$/.exec(word) ?? /^(\d{1,2})h$/.exec(word) ?? /^(\d{1,2})(am|pm)$/.exec(word);
  if (!clock) return null;
  const hour = Number(clock[1]);
  const minute = clock[2] && /^\d{2}$/.test(clock[2]) ? Number(clock[2]) : 0;
  const meridiem = [clock[2], clock[3]].find(part => part === 'am' || part === 'pm') as 'am' | 'pm' | undefined;
  if (hour > 23 || minute > 59) return null;
  // 15:30 and 09:30 say which half of the day they are.
  const explicit = hour >= 13 || hour === 0 || (clock[1]?.length === 2 && clock[1].startsWith('0'));
  return {length: 1, time: {hour, minute}, explicit, ...(meridiem ? {meridiem} : {})};
}

/** An hour said as a word or digits, 0 to 23. */
function hourAt(list: readonly string[], start: number, language: VoiceLanguage): {value: number; length: number} | null {
  const run = cardinalAt(list, start, language, 3);
  return run && run.value <= 23 ? run : null;
}

/** Minutes said after an hour: "thirty", "forty five", "e meia", "e um quarto", "e vinte". */
function minutesAt(list: readonly string[], start: number, language: VoiceLanguage): {value: number; length: number} | null {
  if (language === 'pt') {
    if (list[start] !== 'e') return null;
    if (list[start + 1] === 'meia') return {value: 30, length: 2};
    if (list[start + 1] === 'um' && list[start + 2] === 'quarto') return {value: 15, length: 3};
    const run = cardinalAt(list, start + 1, language, 3);
    if (!run || run.value < 1 || run.value > 59) return null;
    return {value: run.value, length: run.length + 1 + (/^minutos?$/.test(list[start + 1 + run.length] ?? '') ? 1 : 0)};
  }
  const word = list[start] ?? '';
  // Ten oh five.
  if (word === 'oh') {
    const digit = digitWord(list[start + 1] ?? '', language);
    return digit !== undefined && digit > 0 ? {value: digit, length: 2} : null;
  }
  const run = cardinalAt(list, start, language, 2);
  return run && run.value >= 1 && run.value <= 59 && (run.value >= 10 || run.length > 1 || /^\d{2}$/.test(word)) ? run : null;
}

/** Which half of the day was said after a time: "pm", "in the afternoon", "da tarde". */
function meridiemAt(list: readonly string[], start: number, language: VoiceLanguage): {value: 'am' | 'pm'; length: number} | null {
  const word = list[start] ?? '';
  if (word === 'am' || word === 'pm') return {value: word, length: 1};
  if (language === 'en') {
    if (word === 'in' && list[start + 1] === 'the') {
      const part = list[start + 2];
      if (part === 'morning') return {value: 'am', length: 3};
      if (part === 'afternoon' || part === 'evening') return {value: 'pm', length: 3};
    }
    if (word === 'at' && list[start + 1] === 'night') return {value: 'pm', length: 2};
    if (word === 'tonight') return {value: 'pm', length: 1};
    return null;
  }
  if (word === 'da' || word === 'de') {
    const part = list[start + 1];
    if (part === 'manha' || part === 'madrugada') return {value: 'am', length: 2};
    if (part === 'tarde' || part === 'noite') return {value: 'pm', length: 2};
  }
  return null;
}

/** A spoken time after "at" or "às": "ten", "three thirty", "half past ten", "três e meia", "um quarto para as dez". */
function spokenTime(list: readonly string[], start: number, language: VoiceLanguage): Found | null {
  const word = list[start] ?? '';
  const written = writtenTime(word);
  if (written) return written;
  if (language === 'en') {
    if (word === 'noon' || word === 'midday') return {length: 1, time: {hour: 12, minute: 0}, explicit: true};
    if (word === 'midnight') return {length: 1, time: {hour: 0, minute: 0}, explicit: true};
    // Half past ten, quarter to ten, twenty past three.
    const fraction = word === 'half' ? {value: 30, length: 1} : word === 'quarter' ? {value: 15, length: 1} : word === 'a' && list[start + 1] === 'quarter' ? {value: 15, length: 2} : cardinalAt(list, start, language, 2);
    if (fraction) {
      let at = start + fraction.length;
      if (/^minutes?$/.test(list[at] ?? '')) at += 1;
      const relation = list[at];
      if ((relation === 'past' || relation === 'to') && fraction.value >= 1 && fraction.value <= 30) {
        const hour = hourAt(list, at + 1, language);
        if (!hour || hour.value < 1 || hour.value > 12) return null;
        const time = relation === 'past' ? {hour: hour.value, minute: fraction.value} : {hour: (hour.value + 11) % 12 || 12, minute: 60 - fraction.value};
        return {length: at + 1 + hour.length - start, time};
      }
    }
    const hour = hourAt(list, start, language);
    if (!hour) return null;
    let length = hour.length;
    let minute = 0;
    if (list[start + length] === 'oclock') length += 1;
    else {
      const minutes = minutesAt(list, start + length, language);
      if (minutes) { minute = minutes.value; length += minutes.length; }
    }
    return {length, time: {hour: hour.value, minute}, explicit: hour.value >= 13 || hour.value === 0};
  }
  // Um quarto para as dez, dez para as onze: minutes before the hour.
  const before = word === 'um' && list[start + 1] === 'quarto' ? {value: 15, length: 2} : cardinalAt(list, start, language, 3);
  if (before) {
    let at = start + before.length;
    if (/^minutos?$/.test(list[at] ?? '')) at += 1;
    if (list[at] === 'para' && (list[at + 1] === 'as' || list[at + 1] === 'a') && before.value >= 1 && before.value <= 30) {
      const hour = hourAt(list, at + 2, language);
      if (!hour || hour.value < 1) return null;
      return {length: at + 2 + hour.length - start, time: {hour: hour.value - 1 || 0, minute: 60 - before.value}, explicit: hour.value - 1 >= 13};
    }
  }
  if (word === 'meio' && list[start + 1] === 'dia') return {length: 2, time: {hour: 12, minute: 0}, explicit: true};
  if (word === 'meia' && list[start + 1] === 'noite') return {length: 2, time: {hour: 0, minute: 0}, explicit: true};
  const hour = hourAt(list, start, language);
  if (!hour) return null;
  let length = hour.length;
  if (/^horas?$/.test(list[start + length] ?? '')) length += 1;
  let minute = 0;
  const minutes = minutesAt(list, start + length, language);
  if (minutes) { minute = minutes.value; length += minutes.length; }
  return {length, time: {hour: hour.value, minute}, explicit: hour.value >= 13 || hour.value === 0};
}

/** A time at `start`, with or without "at": written times anywhere, spoken ones after "at" or "às". */
function timeAt(list: readonly string[], start: number, language: VoiceLanguage): Found | null {
  const word = list[start] ?? '';
  if (['noon', 'midday', 'midnight'].includes(word) || (word === 'meio' && list[start + 1] === 'dia') || (word === 'meia' && list[start + 1] === 'noite')) return spokenTime(list, start, language);
  const written = writtenTime(word);
  if (written) return written;
  if (AT[language].has(word)) {
    const spoken = spokenTime(list, start + 1, language);
    return spoken ? {...spoken, length: spoken.length + 1} : null;
  }
  // "Um quarto para as dez" needs no "às".
  if (language === 'pt') {
    const spoken = spokenTime(list, start, language);
    if (spoken && list.slice(start, start + spoken.length).includes('para')) return spoken;
  }
  return null;
}

/**
 * A spoken date and time, read relative to the device's clock: "amanhã",
 * "next Tuesday at ten", "às três e meia", "22 de dezembro às 15h". Every
 * word must be understood, or nothing is read: "sometime next week" gives
 * null. A time said without its half of the day (three, not three pm) is
 * in working hours: one to six are afternoon, seven to twelve morning.
 */
export function readWhen(text: string, language: VoiceLanguage, now: Date, dayFirst: boolean): {date?: Ymd; time?: Hm} | null {
  const list = words(text);
  let date: Ymd | undefined;
  let time: Hm | undefined;
  let explicit = false;
  let meridiem: 'am' | 'pm' | undefined;
  let index = 0;
  while (index < list.length) {
    const word = list[index] ?? '';
    const half = time && !meridiem ? meridiemAt(list, index, language) : null;
    if (half) { meridiem = half.value; index += half.length; continue; }
    const when = (!time ? timeAt(list, index, language) : null) ?? (!date ? dateAt(list, index, language, now, dayFirst) : null);
    if (when) {
      if (when.date) date = when.date;
      if (when.time) { time = when.time; explicit = when.explicit === true; meridiem = when.meridiem; }
      index += when.length;
      continue;
    }
    if (FILLER[language].has(word) || (language === 'en' && word === 'oclock') || (language === 'pt' && /^horas?$/.test(word))) { index += 1; continue; }
    return null;
  }
  if (!date && !time) return null;
  if (time) {
    let hour = time.hour;
    if (meridiem) {
      if (hour > 12) return null;
      if (meridiem === 'pm' && hour < 12) hour += 12;
      if (meridiem === 'am' && hour === 12) hour = 0;
    } else if (!explicit && hour >= 1 && hour <= 6) {
      hour += 12;
    }
    time = {hour, minute: time.minute};
  }
  return {...(date ? {date} : {}), ...(time ? {time} : {})};
}

// ---------------------------------------------------------------------------
// A step's fields

/** A field a voice answer may fill, by the key its step keeps it under. */
export type VoiceSlot = {key: string; label: string};

/** Words a member may say between a field's name and its answer: "phone is…", "email é…". */
const LINKS = new Set(['is', 'e', 'are', 'sao']);

/**
 * What was said for each field of a step. With one field, all of it. With
 * several, each field's answer follows its name, as in "Phone 912 345 678,
 * email ana arroba exemplo ponto pt": the words before the first name
 * answer the first field, unless its name is said later. A name is matched
 * as whole words, without case or accents; the longest name wins where
 * two start alike. Only the first time a name is said counts. What follows
 * a name two fields share is given to neither: the member fills them.
 */
export function splitByLabel(heard: string, slots: readonly VoiceSlot[]): Map<string, string> {
  const result = new Map<string, string>();
  const first = slots[0];
  if (!first) return result;
  if (slots.length === 1) {
    const all = heard.trim();
    if (all) result.set(first.key, all);
    return result;
  }
  const raw = heard.trim().split(/\s+/).filter(Boolean);
  // Each heard word's folded parts ("e-mail" is "e", "mail"), and the heard word each part is from.
  const parts = raw.flatMap((word, index) => words(word).map(part => ({part, index})));
  const labels = slots.map(slot => ({key: slot.key, words: words(slot.label)})).filter(slot => slot.words.length > 0).sort((a, b) => b.words.length - a.words.length);
  const shared = new Set(labels.filter(label => labels.some(other => other.key !== label.key && other.words.join(' ') === label.words.join(' '))).map(label => label.key));
  const marks: {key: string; start: number; end: number}[] = [];
  for (let at = 0; at < parts.length;) {
    const start = parts[at]?.index ?? 0;
    const wordStart = at === 0 || parts[at - 1]?.index !== start;
    const match = wordStart ? labels.find(label => {
      if (!shared.has(label.key) && marks.some(mark => mark.key === label.key)) return false;
      if (!label.words.every((word, offset) => parts[at + offset]?.part === word)) return false;
      // The name ends where a heard word ends.
      const last = parts[at + label.words.length - 1]?.index;
      return parts[at + label.words.length]?.index !== last;
    }) : undefined;
    if (!match) { at += 1; continue; }
    at += match.words.length;
    let end = (parts[at - 1]?.index ?? start) + 1;
    if (LINKS.has(parts[at]?.part ?? '') && parts[at + 1]?.index !== parts[at]?.index) { end += 1; at += 1; }
    marks.push({key: match.key, start, end});
  }
  const take = (from: number, to: number) => trimSeparators(raw.slice(from, to).join(' '));
  const lead = take(0, marks[0]?.start ?? raw.length);
  if (lead && !marks.some(mark => mark.key === first.key)) result.set(first.key, lead);
  marks.forEach((mark, position) => {
    const text = take(mark.end, marks[position + 1]?.start ?? raw.length);
    if (text && !shared.has(mark.key)) result.set(mark.key, text);
  });
  return result;
}
