import {describe, expect, it} from 'vitest';
import type {FoundPlace} from './addressLookup';
import {houseNumber, lacksNumber, numberQuery, numberSuggestions, streetLine, streetQuery, withNumber, words} from './houseNumber';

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
    expect(numberSuggestions(listed, picked, '7')).toEqual({shown: [seven, seventy, flat, inTitle], exact: [seven], here: 4});
    expect(numberSuggestions([seventy], picked, '7')).toEqual({shown: [seventy], exact: [], here: 1});
    expect(streetQuery(garrett)).toBe('Rua Garrett, Lisboa');
  });
});
