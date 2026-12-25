import {describe, expect, it} from 'vitest';
import type {ObjectField} from './api';
import {matchOption, readEmail, readNumber, readPhone, readVoiceValue, readWhen, readYesNo, splitByLabel, voiceLanguage, type ReadContext} from './voiceRead';

// A fixed clock: Tuesday 22 December 2026, 10:00 on the device.
const now = new Date(2026, 11, 22, 10, 0);
const en: ReadContext = {language: 'en', now, dayFirst: true};
const pt: ReadContext = {language: 'pt', now, dayFirst: true};

function field(type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName: `f_${type}`, label: type, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

const read = (type: ObjectField['type'], heard: string, context: ReadContext, extra: Partial<ObjectField> = {}) => readVoiceValue(field(type, extra), heard, context);

describe('the language a transcript is read in', () => {
  it('knows English and Portuguese, and no other', () => {
    expect(voiceLanguage('en')).toBe('en');
    expect(voiceLanguage('pt-PT')).toBe('pt');
    expect(voiceLanguage('fr')).toBeNull();
  });

  it('fills text in any language, and leaves typed fields alone in a language it does not know', () => {
    const fr: ReadContext = {language: null, now, dayFirst: true};
    expect(read('text', 'Bonjour', fr)).toEqual({ok: true, value: 'Bonjour'});
    expect(read('number', '12', fr)).toEqual({ok: false, reason: 'language'});
  });
});

describe('text and long text', () => {
  it('are the words as heard, without the separators around them', () => {
    expect(read('text', '  Boiler pressure is low.  ', en)).toEqual({ok: true, value: 'Boiler pressure is low.'});
    expect(read('long_text', 'A caldeira perde pressão, ', pt)).toEqual({ok: true, value: 'A caldeira perde pressão'});
    expect(readVoiceValue(null, 'Ana Silva', pt)).toEqual({ok: true, value: 'Ana Silva'});
  });

  it('refuses nothing heard', () => {
    expect(read('text', ' , ', en).ok).toBe(false);
  });
});

describe('numbers and money', () => {
  it('reads English digits and words', () => {
    expect(readNumber('12', 'en')).toBe('12');
    expect(readNumber('1,250.5', 'en')).toBe('1250.5');
    expect(readNumber('twenty five', 'en')).toBe('25');
    expect(readNumber('two thousand three hundred and four', 'en')).toBe('2304');
    expect(readNumber('twelve point five', 'en')).toBe('12.5');
    expect(readNumber('minus three', 'en')).toBe('-3');
    expect(readNumber('15 percent', 'en')).toBe('15');
  });

  it('reads Portuguese digits, words and decimal commas', () => {
    expect(readNumber('12,5', 'pt')).toBe('12.5');
    expect(readNumber('1.250,75', 'pt')).toBe('1250.75');
    expect(readNumber('1 250', 'pt')).toBe('1250');
    expect(readNumber('doze vírgula cinco', 'pt')).toBe('12.5');
    expect(readNumber('mil e duzentos', 'pt')).toBe('1200');
    expect(readNumber('cento e vinte e três', 'pt')).toBe('123');
    expect(readNumber('quinze por cento', 'pt')).toBe('15');
  });

  it('keeps a written number\'s sign and size, or refuses it', () => {
    expect(readNumber('-12.5', 'en')).toBe('-12.5');
    expect(readNumber('−3', 'en')).toBe('-3');
    expect(readNumber('-12,5', 'pt')).toBe('-12.5');
    expect(readNumber('.5', 'en')).toBe('0.5');
    expect(readNumber(',5', 'pt')).toBe('0.5');
    expect(readNumber('-.5', 'en')).toBe('-0.5');
    expect(read('currency', '-80,00 €', pt)).toEqual({ok: true, value: '-80'});
    // Said, the same: "minus" and "menos" only in front.
    expect(readNumber('minus 12.5', 'en')).toBe('-12.5');
    expect(readNumber('menos doze vírgula cinco', 'pt')).toBe('-12.5');
    expect(readNumber('twelve minus', 'en')).toBeNull();
    expect(readNumber('minus minus 3', 'en')).toBeNull();
    expect(readNumber('minus -3', 'en')).toBeNull();
    // A mark that would be dropped, or read as another number, refuses the whole.
    expect(readNumber('.5', 'pt')).toBeNull();
    expect(readNumber(',5', 'en')).toBeNull();
    expect(readNumber('12 - 5', 'en')).toBeNull();
    expect(readNumber('-€12', 'en')).toBeNull();
    expect(readNumber('5-', 'en')).toBeNull();
    expect(readNumber('twenty-five', 'en')).toBe('25');
  });

  it('reads money with its unit and cents', () => {
    expect(read('currency', 'doze euros e cinquenta', pt)).toEqual({ok: true, value: '12.5'});
    expect(read('currency', '€ 80,00', pt)).toEqual({ok: true, value: '80'});
    expect(read('currency', 'twelve euros fifty cents', en)).toEqual({ok: true, value: '12.5'});
    expect(read('currency', '£40', en)).toEqual({ok: true, value: '40'});
  });

  it('refuses what is not one number', () => {
    // A comma is a decimal in Portuguese and a thousands mark in English: each is refused where it would be a guess.
    expect(readNumber('1,5', 'en')).toBeNull();
    expect(readNumber('1.5', 'pt')).toBeNull();
    expect(readNumber('five twenty', 'en')).toBeNull();
    expect(readNumber('um dois', 'pt')).toBeNull();
    expect(readNumber('about twelve', 'en')).toBeNull();
    expect(read('number', 'muitos', pt)).toEqual({ok: false, reason: 'number'});
    // Money keeps two decimals.
    expect(read('currency', '12,555', pt)).toEqual({ok: false, reason: 'number'});
  });
});

describe('phone numbers', () => {
  it('reads spoken digits and numbers', () => {
    expect(readPhone('nove um dois três quatro cinco seis sete oito', 'pt')).toBe('912345678');
    expect(readPhone('912 345 678', 'pt')).toBe('912345678');
    expect(readPhone('novecentos e doze, trezentos e quarenta e cinco, seiscentos e setenta e oito', 'pt')).toBe('912345678');
    expect(readPhone('mais três cinco um 912 345 678', 'pt')).toBe('+351912345678');
    expect(readPhone('oh two oh, double seven nine four six oh', 'en')).toBe('020779460');
    expect(readPhone('+44 20 7946 0958', 'en')).toBe('+442079460958');
  });

  it('refuses words that are not digits', () => {
    expect(readPhone('call me later', 'en')).toBeNull();
    expect(readPhone('nove um', 'pt')).toBeNull();
    expect(read('phone', 'o número dela', pt)).toEqual({ok: false, reason: 'phone'});
  });
});

describe('email addresses', () => {
  it('reads "at" and "dot" in either language', () => {
    expect(readEmail('ana arroba exemplo ponto pt')).toBe('ana@exemplo.pt');
    expect(readEmail('ana ponto silva arroba exemplo ponto com ponto pt')).toBe('ana.silva@exemplo.com.pt');
    expect(readEmail('bob at example dot com')).toBe('bob@example.com');
    expect(readEmail('Bob_Smith@Example.com.')).toBe('bob_smith@example.com');
    expect(readEmail('ana underscore lima at mail dash box dot org')).toBe('ana_lima@mail-box.org');
  });

  it('refuses what is not one address', () => {
    expect(readEmail('ana exemplo ponto pt')).toBeNull();
    expect(readEmail('ana at at example dot com')).toBeNull();
    expect(readEmail('ana at example')).toBeNull();
    expect(read('email', 'send it to me', en)).toEqual({ok: false, reason: 'email'});
  });
});

describe('yes and no', () => {
  it('reads one word that says it', () => {
    expect(readYesNo('Yes.', 'en')).toBe(true);
    expect(readYesNo('no', 'en')).toBe(false);
    expect(readYesNo('Sim', 'pt')).toBe(true);
    expect(readYesNo('Não', 'pt')).toBe(false);
    expect(read('boolean', 'sim', pt)).toEqual({ok: true, value: true});
  });

  it('refuses anything else', () => {
    expect(readYesNo('maybe', 'en')).toBeNull();
    expect(readYesNo('yes and no', 'en')).toBeNull();
    expect(readYesNo('yes', 'pt')).toBeNull();
    expect(read('boolean', 'talvez', pt)).toEqual({ok: false, reason: 'boolean'});
  });
});

describe('picklists', () => {
  const options = [
    {value: 'low', label: 'Low', active: true, default: false},
    {value: 'high', label: 'High', active: true, default: false},
    {value: 'very_high', label: 'Very high', active: true, default: false},
    {value: 'old', label: 'Urgent', active: false, default: false},
  ];
  const pt = [
    {value: 'boiler', label: 'Caldeira', active: true, default: false},
    {value: 'heat_pump', label: 'Bomba de calor', active: true, default: false},
    {value: 'solar', label: 'Painel solar', active: true, default: false},
    {value: 'solar_water', label: 'Painel solar térmico', active: true, default: false},
  ];

  it('matches a label by its words, in the member\'s language, without case or accents', () => {
    expect(matchOption(options, 'high')).toEqual({ok: true, value: 'high'});
    expect(matchOption(options, 'Very High.')).toEqual({ok: true, value: 'very_high'});
    expect(matchOption(options, 'it is very high')).toEqual({ok: true, value: 'very_high'});
    expect(matchOption(pt, 'é a caldeira')).toEqual({ok: true, value: 'boiler'});
    expect(matchOption(pt, 'bomba')).toEqual({ok: true, value: 'heat_pump'});
    expect(matchOption(pt, 'painel solar termico')).toEqual({ok: true, value: 'solar_water'});
  });

  it('refuses no match, an inactive option and a tie', () => {
    expect(matchOption(options, 'medium')).toEqual({ok: false, reason: 'option_none'});
    expect(matchOption(options, 'urgent')).toEqual({ok: false, reason: 'option_none'});
    expect(matchOption(pt, 'painel')).toEqual({ok: false, reason: 'option_tie'});
    expect(read('picklist', 'medium', en, {options})).toEqual({ok: false, reason: 'option_none'});
  });
});

describe('dates and times', () => {
  const when = (text: string, language: 'en' | 'pt') => readWhen(text, language, now, true);

  it('reads English days relative to the device clock', () => {
    expect(when('today', 'en')).toEqual({date: {year: 2026, month: 12, day: 22}});
    expect(when('tomorrow', 'en')).toEqual({date: {year: 2026, month: 12, day: 23}});
    expect(when('the day after tomorrow', 'en')).toEqual({date: {year: 2026, month: 12, day: 24}});
    // Today is a Tuesday: next Tuesday is a week away, Friday this week.
    expect(when('next Tuesday', 'en')).toEqual({date: {year: 2026, month: 12, day: 29}});
    expect(when('on Friday', 'en')).toEqual({date: {year: 2026, month: 12, day: 25}});
    expect(when('in three days', 'en')).toEqual({date: {year: 2026, month: 12, day: 25}});
    expect(when('in a week', 'en')).toEqual({date: {year: 2026, month: 12, day: 29}});
    expect(when('January 5th 2027', 'en')).toEqual({date: {year: 2027, month: 1, day: 5}});
    expect(when('the twenty third of December', 'en')).toEqual({date: {year: 2026, month: 12, day: 23}});
    expect(when('5/1/2027', 'en')).toEqual({date: {year: 2027, month: 1, day: 5}});
  });

  it('reads Portuguese days relative to the device clock', () => {
    expect(when('amanhã', 'pt')).toEqual({date: {year: 2026, month: 12, day: 23}});
    expect(when('depois de amanhã', 'pt')).toEqual({date: {year: 2026, month: 12, day: 24}});
    expect(when('na próxima terça-feira', 'pt')).toEqual({date: {year: 2026, month: 12, day: 29}});
    expect(when('sexta', 'pt')).toEqual({date: {year: 2026, month: 12, day: 25}});
    expect(when('daqui a duas semanas', 'pt')).toEqual({date: {year: 2027, month: 1, day: 5}});
    expect(when('vinte e três de dezembro', 'pt')).toEqual({date: {year: 2026, month: 12, day: 23}});
    expect(when('5 de janeiro de 2027', 'pt')).toEqual({date: {year: 2027, month: 1, day: 5}});
    // A day of the month alone is the next one from today.
    expect(when('dia 5', 'pt')).toEqual({date: {year: 2027, month: 1, day: 5}});
    expect(when('dia 22', 'pt')).toEqual({date: {year: 2026, month: 12, day: 22}});
  });

  it('reads times, with working hours where the half of the day is not said', () => {
    expect(when('next Tuesday at ten', 'en')).toEqual({date: {year: 2026, month: 12, day: 29}, time: {hour: 10, minute: 0}});
    expect(when('tomorrow at half past three', 'en')).toEqual({date: {year: 2026, month: 12, day: 23}, time: {hour: 15, minute: 30}});
    expect(when('at quarter to nine in the morning', 'en')).toEqual({time: {hour: 8, minute: 45}});
    expect(when('at 3 pm', 'en')).toEqual({time: {hour: 15, minute: 0}});
    expect(when('at seven thirty pm', 'en')).toEqual({time: {hour: 19, minute: 30}});
    expect(when('at noon', 'en')).toEqual({time: {hour: 12, minute: 0}});
    expect(when('amanhã às três e meia', 'pt')).toEqual({date: {year: 2026, month: 12, day: 23}, time: {hour: 15, minute: 30}});
    expect(when('às dez da manhã', 'pt')).toEqual({time: {hour: 10, minute: 0}});
    expect(when('às nove da noite', 'pt')).toEqual({time: {hour: 21, minute: 0}});
    expect(when('quinta às 14h30', 'pt')).toEqual({date: {year: 2026, month: 12, day: 24}, time: {hour: 14, minute: 30}});
    expect(when('um quarto para as dez', 'pt')).toEqual({time: {hour: 9, minute: 45}});
    expect(when('ao meio-dia', 'pt')).toEqual({time: {hour: 12, minute: 0}});
    expect(when('às 09:30', 'pt')).toEqual({time: {hour: 9, minute: 30}});
  });

  it('fills date and date-time fields, and refuses what is unclear', () => {
    expect(read('date', 'amanhã', pt)).toEqual({ok: true, value: '2026-12-23'});
    expect(read('date_time', 'amanhã às três e meia', pt)).toEqual({ok: true, value: '2026-12-23T15:30'});
    expect(read('date_time', 'next Tuesday at ten', en)).toEqual({ok: true, value: '2026-12-29T10:00'});
    // A time alone is today's.
    expect(read('date_time', 'at four', en)).toEqual({ok: true, value: '2026-12-22T16:00'});
    // A date and time field heard without a time asks for it.
    expect(read('date_time', 'tomorrow', en)).toEqual({ok: false, reason: 'time'});
    expect(read('date', 'sometime next week', en)).toEqual({ok: false, reason: 'date'});
    expect(read('date', 'logo se vê', pt)).toEqual({ok: false, reason: 'date'});
    expect(read('date', '31 de fevereiro', pt)).toEqual({ok: false, reason: 'date'});
    expect(read('date', 'at ten', en)).toEqual({ok: false, reason: 'date'});
    expect(read('date_time', 'at 25:00', en)).toEqual({ok: false, reason: 'date'});
  });
});

describe('types a voice answer does not read', () => {
  it('leaves them for the member', () => {
    for (const type of ['url', 'address', 'lookup', 'multi_picklist', 'text_list', 'related_to'] as const) {
      expect(read(type, 'anything', en)).toEqual({ok: false, reason: 'not_read'});
    }
  });
});

describe('a step with several fields', () => {
  const slots = [{key: 'name', label: 'Name'}, {key: 'phone', label: 'Phone'}, {key: 'email', label: 'Email'}, {key: 'mobile', label: 'Mobile phone'}];

  it('gives nothing to either of two fields with one name', () => {
    const two = [{key: 'name', label: 'Nome'}, {key: 'site', label: 'Morada'}, {key: 'custom:site', label: 'Morada'}];
    expect(Object.fromEntries(splitByLabel('Ana, morada Rua das Flores 1', two))).toEqual({name: 'Ana'});
    expect(Object.fromEntries(splitByLabel('morada Rua das Flores 1, morada Rua Nova 2', two))).toEqual({});
  });

  it('gives each field what follows its name', () => {
    const split = splitByLabel('Ana Silva, phone is 912 345 678, email ana at example dot com', slots);
    expect(Object.fromEntries(split)).toEqual({name: 'Ana Silva', phone: '912 345 678', email: 'ana at example dot com'});
    // The longer name wins: "mobile phone" is not "phone".
    expect(Object.fromEntries(splitByLabel('mobile phone 912', slots))).toEqual({mobile: '912'});
  });

  it('gives a single field everything, its name included', () => {
    expect(Object.fromEntries(splitByLabel('Phone the office', [{key: 'notes', label: 'Phone'}]))).toEqual({notes: 'Phone the office'});
  });

  it('matches names without case or accents, in Portuguese too', () => {
    const split = splitByLabel('Telefone é 912 345 678 e-mail ana arroba exemplo ponto pt', [{key: 'phone', label: 'Telefone'}, {key: 'email', label: 'E-mail'}]);
    expect(Object.fromEntries(split)).toEqual({phone: '912 345 678', email: 'ana arroba exemplo ponto pt'});
  });
});
