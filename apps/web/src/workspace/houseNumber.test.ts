import {describe, expect, it} from 'vitest';
import type {FoundPlace} from './addressLookup';
import {doorOf, houseNumber, isOnStreet, lacksNumber, numberQuery, numberSuggestions, streetLine, streetQuery, withNumber, words} from './houseNumber';

const garrett: FoundPlace = {line1: 'Rua Garrett', street: 'Rua Garrett', number: '', postcode: '1200-203', locality: 'Lisboa', region: 'Lisboa', country: 'PT'};
const downing: FoundPlace = {line1: 'Downing St', street: 'Downing St', number: '', postcode: 'SW1A 2AA', locality: 'London', region: 'England', country: 'GB'};

describe('a house number on a picked street', () => {
  it('is asked for only where the parts are a street and no number', () => {
    expect(lacksNumber(garrett)).toBe(true);
    // A street whose name ends in a number is judged by its parts, not its text.
    expect(lacksNumber({...garrett, line1: 'Rua 25', street: 'Rua 25'})).toBe(true);
    expect(lacksNumber({...garrett, number: '73'})).toBe(false);
    expect(lacksNumber({...garrett, line1: '', street: ''})).toBe(false);
  });

  it('is written and asked for as the country writes it', () => {
    expect(numberQuery(garrett, '73')).toBe('Rua Garrett 73, Lisboa');
    expect(numberQuery(downing, '10')).toBe('10 Downing St, London');
    expect(streetLine('Rua Garrett', '73', '')).toBe('Rua Garrett 73');
    expect(houseNumber('  73   A ')).toBe('73 A');
  });

  it('is not asked for without a digit, and the town goes before the text is too long', () => {
    expect(numberQuery(garrett, '')).toBeNull();
    expect(numberQuery(garrett, 'Lote')).toBeNull();
    expect(numberQuery({...garrett, street: 'R'.repeat(195)}, '73')).toBe(`${'R'.repeat(195)} 73`);
  });

  it('is kept as typed without the street’s postcode, which is that of another stretch', () => {
    expect(withNumber(garrett, '999')).toEqual({line1: 'Rua Garrett 999', postcode: '', locality: 'Lisboa', region: 'Lisboa', country: 'PT'});
    expect(withNumber(downing, '10a').line1).toBe('10a Downing St');
  });
});

describe('a number with its floor and flat', () => {
  it.each([
    ['73 2.º Dto', '73', '2.º', 'Dto'], ['73, 2º esq.', '73', '2º', 'esq.'], ['12A 3.º', '12A', '3.º', ''], ['12-A r/c Esq', '12-A', 'r/c', 'Esq'],
    ['73 1 andar B', '73', '1 andar', 'B'], ['73 Dto', '73', '', 'Dto'], ['10 flat 3', '10', '', 'flat 3'], ['Flat 3, 10', '10', '', 'Flat 3'], ['10 2nd floor', '10', '2nd floor', ''],
    ['73 2.ºDto', '73', '2.º', 'Dto'], ['73 3º-D', '73', '3º', 'D'], ['73 2 Dto', '73', '2', 'Dto'], ['73, 2Esq.', '73', '2', 'Esq.'],
    ['n.º 73', '73', '', ''], ['nº73 2.º Dto', '73', '2.º', 'Dto'], ['No. 10', '10', '', ''], ['no. 12A', '12A', '', ''],
  ])('tells %s apart', (typed, number, floor, unit) => expect(doorOf(typed)).toEqual({number, floor, unit}));

  it.each(['73', '12A', '12 A', '73-75', '73 2', 'Lote 5', '5 bis', '1.º'])('leaves %s as it is', typed => expect(doorOf(typed)).toEqual({number: typed, floor: '', unit: ''}));

  it('keeps them out of the street line', () => {
    expect(withNumber(garrett, '73 2.º Dto')).toMatchObject({line1: 'Rua Garrett 73', floor: '2.º', unit: 'Dto'});
    expect(withNumber(downing, 'Flat 3, 10')).toMatchObject({line1: '10 Downing St', unit: 'Flat 3'});
  });
});

describe('whether a line is on a street', () => {
  it.each([
    ['Rua Garrett 5', 'Rua Garrett'], ['R. Garrett, 5', 'Rua Garrett'], ['RUA GARRÉTT n.º 5', 'Rua Garrett'], ['Rua Garrett nº 5', 'Rua Garrett'], ['Rua Garrett', 'R. Garrett'],
    ['10a Downing Street', 'Downing St'], ['Edifício Aurora, Rua Garrett 5', 'Rua Garrett'], ['Av. 5 de Outubro 12', 'Avenida 5 de Outubro'], ['Rua A 5', 'Rua A'],
    ['Estrada Nacional 10 km 5', 'Estrada Nacional 10'],
  ])('%s is on %s', (line, street) => expect(isOnStreet(line, street)).toBe(true));

  it.each([
    ['Rua de Almeida Garrett 5', 'Rua Garrett'], ['Rua Augusta 9', 'Rua A'], ['Rua Garrett Norte 5', 'Rua Garrett'], ['Travessa da Rua Garrett 5', 'Rua Garrett'],
    ['Rua Garretts 5', 'Rua Garrett'], ['Garrett Rua 5', 'Rua Garrett'], ['Rua João I 5', 'Rua João'], ['', 'Rua Garrett'], ['Rua Garrett 5', ''],
  ])('%s is not on %s', (line, street) => expect(isOnStreet(line, street)).toBe(false));
});

describe('a compass letter in North America', () => {
  const main: FoundPlace = {line1: 'Main St', street: 'Main St', number: '', postcode: '80202', locality: 'Denver', region: 'CO', country: 'US'};
  const ask = (title: string, place = main) => numberSuggestions([{title, subtitle: `${place.locality}, United States`}], {place, title: place.street}, '73');
  it.each(['73 N Main St', '73 e Main St', '73 Main St S'])('makes %s another street', title => {
    expect(ask(title)).toMatchObject({exact: [], here: 0});
    expect(isOnStreet(title, 'Main St', 'US')).toBe(false);
  });
  it('is still part of the street’s own name, and a letter elsewhere', () => {
    expect(ask('73 N Main St', {...main, street: 'N Main St'}).exact).toHaveLength(1);
    expect(isOnStreet('73 B Main St', 'Main St', 'US')).toBe(true);
    expect(isOnStreet('73 E Downing St', 'Downing St', 'GB')).toBe(true);
    expect(isOnStreet('Rua Garrett N 73', 'Rua Garrett', 'PT')).toBe(true);
  });
});

describe('the suggestions for a number', () => {
  // As Apple Maps answered on a Mac (probe of 2026-12-26).
  const picked = {place: garrett, title: 'Rua Garrett'};
  it('put the picked street in the picked town first', () => {
    const answered = [
      {title: 'Rua Garrett 73', subtitle: 'São João da Talha, Portugal'},
      {title: 'Rua de Almeida Garrett 73', subtitle: 'Santarém, Portugal'},
      {title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'},
    ];
    expect(numberSuggestions(answered, picked, '73')).toEqual({shown: [answered[2], answered[0], answered[1]], exact: [answered[2]], here: 1});
  });

  it('do not count another street, another town or a street without the number', () => {
    const answered = [
      {title: 'Rua de Almeida Garrett 999', subtitle: 'Lisboa, Portugal'},
      {title: 'Rua Garrett 999', subtitle: 'Peniche, Portugal'},
      {title: 'Rua Garrett', subtitle: 'Lisboa, Portugal'},
    ];
    expect(numberSuggestions(answered, picked, '999')).toEqual({shown: [answered[0], answered[1]], exact: [], here: 0});
  });

  it('take a town for the picked one only when it is all of its name, its postcode aside', () => {
    const at = (locality: string) => ({place: {...garrett, locality}, title: 'Rua Garrett'});
    const exact = (subtitle: string, locality: string, title = 'Rua Garrett 73') => numberSuggestions([{title, subtitle}], at(locality), '73').exact.length;
    for (const said of ['Porto, Portugal', '4000-001 Porto, Portugal', 'Cedofeita, Porto', '4000-001 PORTO']) expect(exact(said, 'Porto'), said).toBe(1);
    for (const other of ['Porto de Mós, Portugal', '2480-300 Porto de Mós', 'Porto Moniz', 'São Pedro do Porto', 'Portugal']) expect(exact(other, 'Porto'), other).toBe(0);
    expect(exact('Porto de Mós, Portugal', 'Porto de Mós')).toBe(1);
    expect([exact('London SW1A 2AA, England', 'London'), exact('Dublin 2, D02 X285', 'Dublin 2'), exact('00187 Roma RM, Italy', 'Roma'), exact('Sydney NSW 2000', 'Sydney'), exact('1012 AB Amsterdam', 'Amsterdam'), exact('San Francisco, CA 94105', 'San Francisco')]).toEqual([1, 1, 1, 1, 1, 1]);
    // The town in the first line.
    expect(exact('', 'Porto', 'Rua Garrett 73, 4000-001 Porto')).toBe(1);
    expect(exact('', 'Porto', 'Rua Garrett 73, Porto de Mós')).toBe(0);
  });

  it('offer the plain number beside one with a letter, without taking it for that', () => {
    const [plain, own] = [{title: 'Rua Garrett 12', subtitle: 'Lisboa, Portugal'}, {title: 'Rua Garrett 12A', subtitle: 'Lisboa, Portugal'}];
    expect(numberSuggestions([plain], picked, '12A')).toEqual({shown: [plain], exact: [], here: 0});
    expect(numberSuggestions([plain, own], picked, '12A')).toEqual({shown: [own, plain], exact: [own], here: 1});
  });

  it('do not take a street named after a date for number 25', () => {
    const answered = [{title: 'Rua 25 de Abril', subtitle: 'Lisboa, Portugal'}, {title: 'Rua 25 de Abril 25', subtitle: 'Lisboa, Portugal'}, {title: 'Rua de Almeida Garrett 25, 2.º Esq', subtitle: 'Lisboa, Portugal'}];
    expect(numberSuggestions(answered, picked, '25').shown).toEqual(answered.slice(1));
    const rue = {title: '25 Rue Garrett Nord', subtitle: 'Paris, France'};
    expect(numberSuggestions([rue], {place: {...garrett, country: 'FR'}, title: 'Rue Garrett'}, '25').shown).toEqual([rue]);
  });

  it('tell a number in the street’s name from the house’s, and one number from a longer one', () => {
    const april = {place: {...garrett, street: 'Rua 25 de Abril'}, title: 'Rua 25 de Abril'};
    expect(numberSuggestions([{title: 'Rua 25 de Abril', subtitle: 'Lisboa, Portugal'}], april, '25').shown).toEqual([]);
    expect(numberSuggestions([{title: 'Rua 25 de Abril 25', subtitle: 'Lisboa, Portugal'}], april, '25').exact).toHaveLength(1);
    expect(numberSuggestions([{title: 'Rua Garrett 73', subtitle: 'Lisboa, Portugal'}], picked, '7').exact).toEqual([]);
  });

  it('know the street by the suggestion’s words too, number first, whatever the accents', () => {
    const answered = [{title: '10 Downing Street', subtitle: 'London SW1A 2AA, England'}];
    expect(numberSuggestions(answered, {place: downing, title: 'Downing Street'}, '10').exact).toHaveLength(1);
    const obidos = {place: {...garrett, street: 'Rua da Direita', locality: 'Óbidos'}, title: 'Rua da Direita'};
    expect(numberSuggestions([{title: 'Rua da Direita 10-A', subtitle: 'Obidos, Portugal'}], obidos, '10A').exact).toHaveLength(1);
    expect(words('Av. 5 de Outubro, 73-A')).toEqual(['av', '5', 'de', 'outubro', '73', 'a']);
  });

  it('read a provider that knows the street’s numbers: all before one is typed, then those that begin with it, and flats', () => {
    const at = (title: string, subtitle = '1200-203 Lisboa') => ({title, subtitle});
    const [seven, seventy, flat, twelve, inTitle] = [at('Rua Garrett 7'), at('Rua Garrett 70'), at('Rua Garrett 7, 2.º Esq'), at('Rua Garrett 12'), at('Rua Garrett 7, Lisboa', '')];
    const listed = [twelve, seventy, flat, seven, inTitle, at('Rua Garrett')];
    expect(numberSuggestions(listed, picked, '')).toEqual({shown: [twelve, seventy, flat, seven, inTitle], exact: [], here: 5});
    expect(numberSuggestions(listed, picked, '7')).toEqual({shown: [seven, inTitle, seventy, flat], exact: [seven, inTitle], here: 4});
    expect(numberSuggestions([seventy], picked, '7')).toEqual({shown: [seventy], exact: [], here: 1});
    expect(streetQuery(garrett)).toBe('Rua Garrett, Lisboa');
  });
});
