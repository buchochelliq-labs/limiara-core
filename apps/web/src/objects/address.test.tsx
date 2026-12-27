import {readFileSync} from 'node:fs';
import {renderToStaticMarkup} from 'react-dom/server';
import {describe, expect, it} from 'vitest';
import {createFixtureObjectsClient, fieldTypes, formatValue, type ObjectDescription, type ObjectField} from './api';
import {AddressDisplay, AddressInput} from './AddressField';
import {
  addressApiValue, addressDraft, addressFormat, addressFormats, addressLines, addressText, COUNTRY_CODES, draftReference, NUMBER_FIRST, countryName,
  countryFromLocale, countryOptions, draftPart, linkSafe, mapsDirectionsUrl, mapsWebUrl, readAddress, withDraftPart, withTypedPart,
} from './address';
import {LanguageProvider, loadMessages} from '../i18n';
import {RecordForm} from './ObjectPages';
import {toApiValue, toDraftValue, withoutUnkeptAddressParts} from './formValues';
import {issueMessage} from './issues';

const home: ObjectField = {apiName: 'custom:home', label: 'Site address', description: null, type: 'address', origin: 'workspace', required: false, unique: false, indexed: true, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1};

const london = {line1: '10 Downing Street', locality: 'London', postcode: 'SW1A 2AA', country: 'GB'};
const cupertino = {line1: '1 Infinite Loop', locality: 'Cupertino', region: 'CA', postcode: '95014', country: 'US', latitude: 37.3318, longitude: -122.0312};
const paris = {line1: '1 Rue de Rivoli', locality: 'Paris', postcode: '75001', country: 'FR'};
const rome = {line1: 'Via del Corso 1', locality: 'Roma', region: 'RM', postcode: '00186', country: 'IT'};

/** The labels of the form's inputs, in document order. */
function labels(markup: string): string[] {
  return [...markup.matchAll(/<label class="ui-field__label" for="[^"]+">([^<]+)<\/label>/g)].map(match => match[1] ?? '');
}

describe('address fields (ADR 0041)', () => {
  it('is a type administrators can add', () => {
    expect(fieldTypes.some(type => type.value === 'address')).toBe(true);
  });

  it('writes each country the way it addresses mail', () => {
    expect(addressLines(london, 'en')).toEqual(['10 Downing Street', 'London', 'SW1A 2AA', 'United Kingdom']);
    expect(addressLines(cupertino, 'en')).toEqual(['1 Infinite Loop', 'Cupertino, CA 95014', 'United States']);
    expect(addressLines(paris, 'en')).toEqual(['1 Rue de Rivoli', '75001 Paris', 'France']);
    expect(addressLines(rome, 'en')).toEqual(['Via del Corso 1', '00186 Roma RM', 'Italy']);
    // No comma without a part after it; a part the country does not write is kept.
    expect(addressLines({locality: 'Cupertino', country: 'US'}, 'en')).toEqual(['Cupertino', 'United States']);
    expect(addressLines({locality: 'Paris', region: 'Île-de-France', country: 'FR'}, 'en')).toEqual(['Paris', 'Île-de-France', 'France']);
    expect(addressLines({line1: 'Somewhere 1', locality: 'Oslo', postcode: '0150'}, 'en')).toEqual(['Somewhere 1', 'Oslo 0150']);
  });

  it('names countries in the member\'s locale and keeps the code', () => {
    expect(countryName('GB', 'fr')).toBe('Royaume-Uni');
    expect(countryName('DE', 'de')).toBe('Deutschland');
    expect(addressLines(london, 'de').at(-1)).toBe('Vereinigtes Königreich');
    const options = countryOptions('fr');
    expect(options).toHaveLength(COUNTRY_CODES.length);
    expect(options.find(option => option.code === 'DE')?.name).toBe('Allemagne');
    // Sorted by name in that locale, not by code.
    const names = options.map(option => option.name);
    expect(names.indexOf('Allemagne')).toBeLessThan(names.indexOf('Belgique'));
    expect(addressApiValue(withDraftPart(addressDraft(null), 'country', 'gb'))).toEqual({country: 'GB'});
  });

  it('reads coordinates only as plain decimals, and sends anything else as typed for the API to refuse', () => {
    const at = (latitude: string, longitude: string) =>
      addressApiValue(withDraftPart(withDraftPart(addressDraft(null), 'latitude', latitude), 'longitude', longitude));
    expect(at('51.5034', '-0.1276')).toEqual({latitude: 51.5034, longitude: -0.1276});
    expect(at('+45', '7')).toEqual({latitude: 45, longitude: 7});
    for (const typed of ['0x5A', '1e2', 'Infinity', '0b1', '0o7', '.5', '5.', '1_000', '١٢']) {
      expect(at(typed, '0')).toEqual({latitude: typed, longitude: 0});
    }
  });

  it('orders and labels the form by the country, with the same parts everywhere', () => {
    const allLabels = (country: string) => labels(renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={withDraftPart(addressDraft(null), 'country', country)} onChange={() => undefined} />));
    // The door's parts (ADR 0053) have their own test below.
    const door = ['Flat or unit', 'Floor', 'Building or house name'];
    const form = (country: string) => allLabels(country).filter(label => !door.includes(label));
    expect(form('GB')).toEqual(['Country', 'Address line 1', 'Address line 2', 'Town or city', 'County', 'Postcode', 'Latitude', 'Longitude']);
    expect(form('US')).toEqual(['Country', 'Address line 1', 'Address line 2', 'City', 'State', 'ZIP code', 'Latitude', 'Longitude']);
    expect(form('FR')).toEqual(['Country', 'Address line 1', 'Address line 2', 'Postcode', 'City', 'Region', 'Latitude', 'Longitude']);
    expect(form('IE')).toContain('Eircode');
    expect(form('')).toEqual(['Country', 'Address line 1', 'Address line 2', 'City', 'Region', 'Postal code', 'Latitude', 'Longitude']);
    for (const format of Object.values(addressFormats)) {
      expect(format.rows.flat().sort()).toEqual(['building', 'floor', 'line1', 'line2', 'locality', 'postcode', 'region', 'unit']);
    }
    expect(addressFormat('us').required).toContain('region');
    expect(addressFormat('GB').required).not.toContain('region');
  });

  it('starts an empty address in a default country, and can leave out the map position', () => {
    expect(countryFromLocale('pt-PT')).toBe('PT');
    expect(countryFromLocale('en-GB')).toBe('GB');
    expect(countryFromLocale('en')).toBe('');
    expect(countryFromLocale('en-001')).toBe('');
    expect(countryFromLocale('not a locale')).toBe('');
    expect(countryFromLocale(undefined)).toBe('');
    const form = (value: string[], defaultCountry?: string) => renderToStaticMarkup(<AddressInput label="Address" locale="en" value={value} defaultCountry={defaultCountry} position={false} onChange={() => undefined} />);
    // Nothing typed yet: the default country is chosen, and the map position is not asked.
    const empty = form(addressDraft(null), 'GB');
    expect(empty).toContain('<option value="GB" selected="">United Kingdom</option>');
    expect(labels(empty)).toEqual(['Country', 'Flat or unit', 'Floor', 'Building or house name', 'Address line 1', 'Address line 2', 'Town or city', 'County', 'Postcode']);
    // A country already in the address is kept.
    expect(form(withDraftPart(addressDraft(null), 'country', 'FR'), 'GB')).toContain('<option value="FR" selected="">France</option>');
    // An address with parts but no country stays without one.
    expect(form(withDraftPart(addressDraft(null), 'line1', '1 High Street'), 'GB')).toContain('<option value="" selected="">No country chosen</option>');
    // A code that is not a country is not offered.
    expect(form(addressDraft(null), 'ZZ')).toContain('<option value="" selected="">No country chosen</option>');
  });

  it('marks the parts a country needs, limits each part, and shows an error', () => {
    const markup = renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={addressDraft(cupertino)} error="postcode has at most 20 printable characters" onChange={() => undefined} />);
    expect(markup).toContain('<legend>Site address</legend>');
    const input = (name: string) => markup.match(new RegExp(`<input[^>]*name="${name}"[^>]*/>`))?.[0] ?? '';
    expect(input('region')).toContain('aria-required="true"');
    expect(input('line2')).not.toContain('aria-required');
    expect(input('postcode')).toContain('maxLength="20"');
    expect(input('line1')).toContain('maxLength="200"');
    expect(markup).toContain('aria-invalid="true"');
    expect(markup).toContain('postcode has at most 20 printable characters');
    expect(markup).toMatch(/aria-describedby="[^"]+-error"/);
    expect(markup).toContain('value="Cupertino"');
    expect(markup).toContain('<option value="US" selected="">United States</option>');
  });

  it('is drafted part by part and sent as one value', () => {
    expect(toDraftValue(home, cupertino)).toEqual(['1 Infinite Loop', '', 'Cupertino', 'CA', '95014', 'US', '37.3318', '-122.0312', '', '', '', '', '', '']);
    expect(toApiValue(home, toDraftValue(home, cupertino))).toEqual(cupertino);
    expect(toApiValue(home, [' 1 Main St ', '', '', '', '', 'us', '', ''])).toEqual({line1: '1 Main St', country: 'US'});
    expect(toApiValue(home, addressDraft(null))).toBeNull();
    expect(toApiValue(home, '')).toBeNull();
    // Coordinates that are not numbers go as typed, for the API to name.
    expect(toApiValue(home, ['', '', '', '', '', '', 'north', '2'])).toEqual({latitude: 'north', longitude: 2});
    expect(formatValue(home, london)).toMatch(/^10 Downing Street, London, SW1A 2AA, /);
  });

  it('shows the address as lines with an Open in Maps link in a new tab', () => {
    const markup = renderToStaticMarkup(<AddressDisplay value={cupertino} locale="en" empty="Not set" />);
    expect(markup).toContain('<span class="object-address__line">Cupertino, CA 95014</span>');
    expect(markup).toContain('href="https://maps.apple.com/?q=1%20Infinite%20Loop,%20Cupertino,%20CA,%2095014,%20US&amp;ll=37.3318,-122.0312"');
    expect(markup).toContain('target="_blank"');
    expect(markup).toContain('rel="noopener noreferrer"');
    expect(markup).toContain('Open in Maps');
    expect(renderToStaticMarkup(<AddressDisplay value={null} empty="Not set" />)).toBe('Not set');
  });

  it('never links a masked address, and shows its mask', () => {
    const masked = {masked: '••••', revealable: true};
    const markup = renderToStaticMarkup(<AddressDisplay value={masked} empty="Not set" />);
    expect(markup).toContain('••••');
    expect(markup).not.toContain('href');
    expect(mapsWebUrl(masked)).toBeNull();
    expect(readAddress(masked)).toBeNull();
    expect(formatValue(home, masked)).toBe('••••');
  });

  it('builds Directions the same way, to the coordinates when stored (ADR 0041 §3)', () => {
    const hostile = {line1: '1 Main St&q=evil.example#frag', locality: 'Spring\nfield', postcode: '‮x', country: 'US'};
    const parsed = new URL(mapsDirectionsUrl(hostile) ?? '');
    expect(parsed.origin).toBe('https://maps.apple.com');
    expect(parsed.hash).toBe('');
    expect([...parsed.searchParams.keys()]).toEqual(['daddr']);
    expect(parsed.searchParams.get('daddr')).toBe('1 Main St&q=evil.example#frag, Spring field, x, US');
    expect(mapsDirectionsUrl({...hostile, latitude: 38.71, longitude: -9.14})).toBe('https://maps.apple.com/?daddr=38.71,-9.14');
    expect(mapsDirectionsUrl({masked: '••••'})).toBeNull();
    expect(mapsDirectionsUrl({})).toBeNull();
  });

  it('keeps every part inside its own query value', () => {
    const hostile = {
      line1: '1 Main St&daddr=evil.example#frag',
      line2: 'javascript:alert(1)',
      locality: 'Spring\nfield\r',
      region: '‮evil‬ ⁦x⁩‎',
      postcode: '?q=1&ll=0,0',
      country: 'US',
    };
    const url = mapsWebUrl(hostile) ?? '';
    expect(url.startsWith('https://maps.apple.com/?q=')).toBe(true);
    const parsed = new URL(url);
    expect(parsed.origin).toBe('https://maps.apple.com');
    expect(parsed.hash).toBe('');
    expect([...parsed.searchParams.keys()]).toEqual(['q']);
    expect(parsed.searchParams.get('q')).toBe('1 Main St&daddr=evil.example#frag, javascript:alert(1), Spring field, evil x, ?q=1&ll=0,0, US');
    expect(url).not.toMatch(/[\u0000-\u001f‎‏‪-‮⁦-⁩]/);
    expect(linkSafe('a\u0000b‮c')).toBe('a b c');
    // Coordinates are only stored numbers, in range.
    expect(mapsWebUrl({latitude: '1&q=x', longitude: 2})).toBeNull();
    expect(mapsWebUrl({latitude: 91, longitude: 2})).toBeNull();
    expect(mapsWebUrl({latitude: 48.85, longitude: 2.35})).toBe('https://maps.apple.com/?ll=48.85,2.35');
    // Unknown keys never reach the link.
    expect(mapsWebUrl({locality: 'Paris', href: 'javascript:alert(1)'})).toBe('https://maps.apple.com/?q=Paris');
  });

  it('puts the address input in the record form', () => {
    const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
    const site = {apiName: 'custom:site', label: 'Site', pluralLabel: 'Sites', description: null, origin: 'workspace', keyPrefix: '002', nameLabel: 'Name', inNavigation: true, sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, version: 1, access, fields: [home]} as ObjectDescription;
    const record = {id: '0020000000000001', name: 'Campus', owner: null, createdAt: '2026-11-20T10:00:00Z', createdBy: null, updatedAt: '2026-11-20T10:00:00Z', updatedBy: null, version: 1, isDeleted: false, archivedAt: null, values: {'custom:home': cupertino}, related: {}};
    const markup = renderToStaticMarkup(<RecordForm client={createFixtureObjectsClient()} object={site} record={record} onCancel={() => undefined} onSaved={() => undefined} />);
    expect(markup).toContain('<legend>Site address</legend>');
    expect(markup).toContain('value="1 Infinite Loop"');
    expect(markup).toContain('ZIP code');
  });
});

describe('the door of an address (ADR 0053)', () => {
  const cottage = {unit: 'Flat 2', building: 'Rose Cottage', line1: '12 High Street', locality: 'Ambleside', postcode: 'LA22 0AA', country: 'GB'};
  const flores = {building: 'Edifício Aurora', line1: 'Rua das Flores 12', floor: '3.º', unit: 'Esq', locality: 'Lisboa', postcode: '1100-148', country: 'PT'};
  const uprn = {reference_type: 'uprn', reference: '100023336956'};

  it('writes the building, unit and floor where the country writes them', () => {
    expect(addressLines(cottage, 'en')).toEqual(['Flat 2', 'Rose Cottage', '12 High Street', 'Ambleside', 'LA22 0AA', 'United Kingdom']);
    expect(addressLines({...cottage, floor: 'Second floor'}, 'en')[0]).toBe('Flat 2, Second floor');
    expect(addressLines(flores, 'pt-PT')).toEqual(['Edifício Aurora', 'Rua das Flores 12, 3.º Esq', '1100-148 Lisboa', 'Portugal']);
    // A missing part leaves no gap, and no comma without a street before it.
    expect(addressLines({line1: 'Rua das Flores 12', unit: 'Esq', country: 'PT'}, 'en')).toEqual(['Rua das Flores 12, Esq', 'Portugal']);
    expect(addressLines({floor: '3.º', unit: 'B', locality: 'Porto'}, 'en')).toEqual(['3.º B', 'Porto']);
    // Number first without a table of its own, and street first for the rest.
    expect(addressLines({unit: 'Unit 4', line1: '10 Long Street', locality: 'Cape Town', country: 'ZA'}, 'en').slice(0, 2)).toEqual(['Unit 4', '10 Long Street']);
    expect(addressLines({unit: 'App. 4', line1: 'Musterstraße 1', postcode: '10115', locality: 'Berlin', country: 'DE'}, 'en')).toEqual(['Musterstraße 1, App. 4', '10115 Berlin', 'Germany']);
    expect(addressLines({unit: 'B', line1: 'Somewhere 1'}, 'en')).toEqual(['Somewhere 1, B']);
    // On one line, the same order with commas.
    expect(addressText(cottage, 'en')).toBe('Flat 2, Rose Cottage, 12 High Street, Ambleside, LA22 0AA, United Kingdom');
    // The reference is never part of the written address.
    expect(addressText({...cottage, ...uprn}, 'en')).not.toContain('100023336956');
  });

  it('orders the form the same way, each part with a label and its limit', () => {
    const form = (country: string) => renderToStaticMarkup(<AddressInput label="Site address" locale="en" position={false} value={withDraftPart(addressDraft(null), 'country', country)} onChange={() => undefined} />);
    expect(labels(form('GB'))).toEqual(['Country', 'Flat or unit', 'Floor', 'Building or house name', 'Address line 1', 'Address line 2', 'Town or city', 'County', 'Postcode']);
    expect(labels(form('PT'))).toEqual(['Country', 'Building or house name', 'Address line 1', 'Floor', 'Flat or unit', 'Address line 2', 'Postcode', 'City', 'Region']);
    expect(labels(form('ZA')).slice(1, 5)).toEqual(['Flat or unit', 'Floor', 'Building or house name', 'Address line 1']);
    expect(labels(form('')).slice(1, 5)).toEqual(['Building or house name', 'Address line 1', 'Floor', 'Flat or unit']);
    const markup = form('PT');
    const input = (name: string) => markup.match(new RegExp(`<input[^>]*name="${name}"[^>]*/>`))?.[0] ?? '';
    expect(input('building')).toContain('maxLength="100"');
    expect(input('unit')).toContain('maxLength="50"');
    expect(input('floor')).toContain('maxLength="20"');
    for (const name of ['building', 'unit', 'floor']) expect(input(name)).not.toContain('aria-required');
    for (const format of [...Object.values(addressFormats), addressFormat('ZA'), addressFormat('')]) {
      expect(format.rows.flat().sort()).toEqual(['building', 'floor', 'line1', 'line2', 'locality', 'postcode', 'region', 'unit']);
    }
  });

  it('labels the new parts in Portuguese', async () => {
    const markup = renderToStaticMarkup(<LanguageProvider preferred={['pt-PT']} initial={{language: 'pt-PT', messages: await loadMessages('pt-PT')}}><AddressInput label="Morada" locale="pt-PT" position={false} value={addressDraft({...flores, ...uprn})} onChange={() => undefined} /></LanguageProvider>);
    expect(labels(markup)).toEqual(expect.arrayContaining(['Nome do edifício ou da casa', 'Andar', 'Apartamento ou fração']));
    expect(markup).toContain('Referência do imóvel');
  });

  it('has no English around an address in the app in Portuguese', async () => {
    const messages = await loadMessages('pt-PT');
    const shown = (element: React.ReactNode) => renderToStaticMarkup(<LanguageProvider preferred={['pt-PT']} initial={{language: 'pt-PT', messages}}>{element}</LanguageProvider>);
    // No locale is passed: the country is named in the app's language, not the browser's.
    const form = (country: string) => shown(<AddressInput label="Morada" value={withDraftPart(addressDraft(null), 'country', country)} onChange={() => undefined} />);
    expect(labels(form('PT'))).toEqual(['País', 'Nome do edifício ou da casa', 'Linha 1 da morada', 'Andar', 'Apartamento ou fração', 'Linha 2 da morada', 'Código postal', 'Localidade', 'Região', 'Latitude', 'Longitude']);
    expect(form('PT')).toContain('Posição no mapa (opcional)');
    expect(form('')).toContain('Nenhum país escolhido');
    expect(form('')).toContain('>Reino Unido</option>');
    const english = new Set(labels(renderToStaticMarkup(<AddressInput label="Address" locale="en" value={addressDraft(null)} onChange={() => undefined} />)));
    for (const country of [...Object.keys(addressFormats), '']) {
      expect(labels(form(country)).filter(label => english.has(label) && label !== 'Latitude' && label !== 'Longitude'), country).toEqual([]);
    }
    const written = shown(<AddressDisplay value={{line1: '1 High Street', country: 'GB'}} empty="" />);
    expect(written).toContain('Reino Unido');
    expect(written).toContain('Abrir em Mapas');
    expect(shown(<AddressDisplay value={{masked: '•••'}} empty="" />)).toContain('title="Não pode ver esta morada."');
  });

  it('drafts the new parts after the old ones, so a kept draft still reads', () => {
    const draft = toDraftValue(home, {...flores, ...uprn}) as string[];
    expect(draft).toEqual(['Rua das Flores 12', '', 'Lisboa', '', '1100-148', 'PT', '', '', 'Edifício Aurora', 'Esq', '3.º', 'uprn', '100023336956', '']);
    expect(toApiValue(home, draft)).toEqual({...flores, ...uprn});
    // A draft kept before the parts existed.
    const old = ['1 Main St', '', 'Springfield', '', '', 'US', '', ''];
    expect(draftPart(old, 'unit')).toBe('');
    expect(toApiValue(home, old)).toEqual({line1: '1 Main St', locality: 'Springfield', country: 'US'});
    expect(toApiValue(home, withDraftPart(old, 'unit', ' Apt 4 '))).toEqual({line1: '1 Main St', locality: 'Springfield', country: 'US', unit: 'Apt 4'});
  });

  it('keeps a known reference by its rule, carries a well-formed one of a type it does not know, and drops the rest', () => {
    expect(readAddress({line1: 'x', ...uprn})).toEqual({line1: 'x', ...uprn});
    // A type added after this client: kept as it is.
    const parcel = {reference_type: 'parcel_id', reference: 'AB-12/3'};
    expect(readAddress({line1: 'x', ...parcel})).toEqual({line1: 'x', ...parcel});
    for (const bad of [
      {reference: '100023336956'},
      {reference_type: 'uprn'},
      {reference_type: 'uprn', reference: '1234567890123'},
      {reference_type: 'uprn', reference: '12a'},
      {reference_type: 'uprn', reference: '１２'},
      {reference_type: 'uprn', reference: 12},
      {reference_type: 'uprn', reference: '<img src=x>'},
      {reference_type: 'UPRN', reference: '1'},
      {reference_type: ' uprn', reference: '1'},
      {reference_type: '<b>', reference: '1'},
      {reference_type: '__proto__', reference: '1'},
      {reference_type: 'parcel_id', reference: ''},
      {reference_type: 'parcel_id', reference: ' 1 '},
      {reference_type: 'parcel_id', reference: 'a\u202Eb'},
      {reference_type: 'parcel_id', reference: 'a\nb'},
      {reference_type: 'parcel_id', reference: 'x'.repeat(101)},
      {reference_type: 'p'.repeat(41), reference: '1'},
    ]) expect(readAddress({line1: 'x', ...bad}), JSON.stringify(bad)).toEqual({line1: 'x'});
  });

  it('sends the reference the form shows, and none when the draft holds a damaged one', () => {
    const draft = addressDraft({...cottage, ...uprn});
    expect(draftReference(draft)).toEqual({type: 'uprn', reference: '100023336956', known: true});
    expect(toApiValue(home, draft)).toEqual({...cottage, ...uprn});
    // A type this client does not know: shown, read-only, and sent as it came.
    const future = addressDraft({...cottage, reference_type: 'parcel_id', reference: 'AB-12/3'});
    expect(draftReference(future)).toEqual({type: 'parcel_id', reference: 'AB-12/3', known: false});
    expect(toApiValue(home, future)).toEqual({...cottage, reference_type: 'parcel_id', reference: 'AB-12/3'});
    const shown = renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={future} onChange={() => undefined} />);
    expect(shown).toContain('parcel_id AB-12/3');
    expect(shown).toContain('Clear the property reference');
    expect(shown).not.toMatch(/<input[^>]*value="(parcel_id|AB-12\/3)"/);
    expect(renderToStaticMarkup(<AddressDisplay value={{...cottage, reference_type: 'parcel_id', reference: 'AB-12/3'}} locale="en" empty="Not set" />).replace(/[\u2068\u2069]/g, '')).toContain('Property reference: parcel_id AB-12/3');
    // Damaged: nothing is shown, so nothing is sent.
    for (const [type, reference] of [['uprn', '12a'], ['uprn', ''], ['', '100023336956'], ['<b>', '1'], ['parcel_id', 'a\u202Eb']] as const) {
      const damaged = withDraftPart(withDraftPart(addressDraft(cottage), 'reference_type', type), 'reference', reference);
      expect(draftReference(damaged)).toBeNull();
      expect(toApiValue(home, damaged)).toEqual(cottage);
      expect(renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={damaged} onChange={() => undefined} />)).not.toContain('Property reference');
    }
  });

  it('carries through the save a text part it does not know, unchanged', () => {
    // A part added after this client, beside values that are not text.
    const stored = {...flores, annex: ' B ', wing: 'East', count: 3, nested: {a: 1}, list: ['x'], flag: true, nothing: null};
    const draft = toDraftValue(home, stored) as string[];
    expect(draft).toHaveLength(14);
    expect(toApiValue(home, draft)).toEqual({...flores, annex: ' B ', wing: 'East'});
    // Editing a part the form knows keeps them.
    expect(toApiValue(home, withTypedPart(draft, 'unit', 'Dto'))).toEqual({...flores, unit: 'Dto', annex: ' B ', wing: 'East'});
    // They are never shown.
    const markup = renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={draft} onChange={() => undefined} />);
    expect(markup).not.toContain('East');
    expect(addressText(stored, 'en')).not.toContain('East');
    expect(mapsWebUrl(stored)).not.toContain('East');
    // An emptied address is cleared whole, whatever it carried.
    let emptied: string[] = draft;
    for (const key of ['building', 'line1', 'floor', 'unit', 'locality', 'postcode', 'country'] as const) emptied = withDraftPart(emptied, key, '');
    expect(toApiValue(home, emptied)).toBeNull();
    // A carried key never stands in for one the form knows, and a damaged slot carries nothing.
    const forged = withDraftPart(addressDraft(flores), 'extra', JSON.stringify({line1: 'Elsewhere', latitude: '1', reference: '9', country: 'XX', annex: 'B', '__proto__': 'x', 'Bad Key': 'x', deep: {a: 1}}));
    expect(toApiValue(home, forged)).toEqual({...flores, annex: 'B'});
    for (const damaged of ['not json', '[1,2]', '"text"', 'null', '{"annex":']) {
      expect(toApiValue(home, withDraftPart(addressDraft(flores), 'extra', damaged))).toEqual(flores);
    }
    // At most 20 parts of 1,000 characters each are carried: more than any part the engine keeps.
    const many = Object.fromEntries(Array.from({length: 21}, (_, index) => [`part_${String(index).padStart(2, '0')}`, 'x']));
    const sentMany = toApiValue(home, toDraftValue(home, {line1: 'x', ...many})) as Record<string, unknown>;
    expect(Object.keys(sentMany).filter(key => key.startsWith('part_'))).toHaveLength(20);
    expect(sentMany).not.toHaveProperty('part_20');
    expect(toApiValue(home, toDraftValue(home, {line1: 'x', annex: 'y'.repeat(1_000)}))).toEqual({line1: 'x', annex: 'y'.repeat(1_000)});
    expect(toApiValue(home, toDraftValue(home, {line1: 'x', annex: 'y'.repeat(1_001)}))).toEqual({line1: 'x'});
    // A key named like something every object has is only a key.
    expect(toApiValue(home, toDraftValue(home, {line1: 'x', constructor: 'v'}))).toEqual({line1: 'x', constructor: 'v'});
    expect(toApiValue(home, toDraftValue(home, JSON.parse('{"line1": "x", "__proto__": "v", "toString": "v"}')))).toEqual({line1: 'x'});
    // A draft kept before the slot existed.
    expect(toApiValue(home, (toDraftValue(home, flores) as string[]).slice(0, 13))).toEqual(flores);
  });

  it('clears the reference when a part that names the property is typed over, and not otherwise', () => {
    const draft = addressDraft({...cottage, region: 'Cumbria', ...uprn});
    for (const name of ['line1', 'building', 'unit', 'floor', 'line2', 'locality', 'region', 'postcode', 'country'] as const) {
      const next = withTypedPart(draft, name, 'changed');
      expect(draftPart(next, name)).toBe('changed');
      expect([draftPart(next, 'reference_type'), draftPart(next, 'reference')], name).toEqual(['', '']);
    }
    for (const name of ['latitude', 'longitude'] as const) {
      expect(draftPart(withTypedPart(draft, name, '1'), 'reference')).toBe('100023336956');
    }
    // Typing the same text changes nothing.
    expect(draftPart(withTypedPart(draft, 'unit', 'Flat 2'), 'reference')).toBe('100023336956');
    expect(draftPart(withTypedPart(draft, 'country', 'GB'), 'reference')).toBe('100023336956');
  });

  it('keeps one list of number-first countries in the engine, the shell and the web', () => {
    const list = (path: string) => {
      const source = readFileSync(new URL(path, import.meta.url), 'utf8');
      const body = /const NUMBER_FIRST: \[&str; (\d+)\] = \[([^\]]*)\]/.exec(source);
      expect(body, path).not.toBeNull();
      const codes = [...(body?.[2] ?? '').matchAll(/"([A-Z]{2})"/g)].map(match => match[1]);
      expect(codes).toHaveLength(Number(body?.[1]));
      return codes;
    };
    expect(list('../../../../crates/platform-objects/src/address.rs')).toEqual([...NUMBER_FIRST]);
    expect(list('../../../device-shell/src-tauri/src/address.rs')).toEqual([...NUMBER_FIRST]);
  });

  it('shows the reference as text the member can clear, never as an input', () => {
    const markup = renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={addressDraft({...cottage, ...uprn})} onChange={() => undefined} />);
    expect(markup).toContain('Property reference');
    expect(markup).toContain('UPRN 100023336956');
    expect(markup).toMatch(/<button[^>]*>.*Clear the property reference.*<\/button>/);
    expect(markup).not.toMatch(/<input[^>]*name="reference/);
    // None to show: no row.
    expect(renderToStaticMarkup(<AddressInput label="Site address" locale="en" value={addressDraft(cottage)} onChange={() => undefined} />)).not.toContain('Property reference');
    const shown = renderToStaticMarkup(<AddressDisplay value={{...cottage, ...uprn}} locale="en" empty="Not set" />);
    expect(shown).toContain('<span class="object-address__line">Flat 2</span>');
    // The type and the value are isolated from the sentence around them.
    expect(shown.replace(/[\u2068\u2069]/g, '')).toContain('Property reference: UPRN 100023336956');
    expect(renderToStaticMarkup(<AddressDisplay value={cottage} locale="en" empty="Not set" />)).not.toContain('Property reference');
    // Hostile text stays text.
    const hostile = renderToStaticMarkup(<AddressDisplay value={{unit: '<script>alert(1)</script>', line1: 'x'}} locale="en" empty="Not set" />);
    expect(hostile).toContain('&lt;script&gt;');
    expect(hostile).not.toContain('<script>');
  });

  it('links to Maps with the door in the country\'s order, never the reference', () => {
    expect(new URL(mapsWebUrl({...cottage, ...uprn}) ?? '').searchParams.get('q')).toBe('Flat 2, Rose Cottage, 12 High Street, Ambleside, LA22 0AA, GB');
    // The floor and the unit as the text writes them: one part after the street, two before it.
    expect(new URL(mapsWebUrl(flores) ?? '').searchParams.get('q')).toBe('Edifício Aurora, Rua das Flores 12, 3.º Esq, Lisboa, 1100-148, PT');
    expect(new URL(mapsDirectionsUrl(flores) ?? '').searchParams.get('daddr')).toBe('Edifício Aurora, Rua das Flores 12, 3.º Esq, Lisboa, 1100-148, PT');
    expect(new URL(mapsWebUrl({...cottage, floor: 'Second floor'}) ?? '').searchParams.get('q')).toBe('Flat 2, Second floor, Rose Cottage, 12 High Street, Ambleside, LA22 0AA, GB');
    // A country code in small letters is the same country.
    expect(new URL(mapsWebUrl({...cottage, country: 'gb'}) ?? '').searchParams.get('q')).toBe('Flat 2, Rose Cottage, 12 High Street, Ambleside, LA22 0AA, GB');
    const hostile = new URL(mapsWebUrl({unit: 'B&ll=0,0#x', line1: 'x', reference_type: 'uprn', reference: '1'}) ?? '');
    expect([...hostile.searchParams.keys()]).toEqual(['q']);
    expect(hostile.hash).toBe('');
  });

  it('leaves out what this version cannot keep when the engine refuses it, so the next save goes through', () => {
    const other: ObjectField = {...home, apiName: 'custom:billing'};
    const stored = {line1: 'Rua das Flores 12', country: 'PT', annex: 'B'};
    const draft = {name: 'Site', 'custom:home': toDraftValue(home, stored), 'custom:billing': toDraftValue(other, stored)};
    const refused = [{field: 'custom:home', code: 'records.address_part_unknown', detail: 'annex is not part of an address'}];
    const next = withoutUnkeptAddressParts([home, other], draft, refused);
    expect(toApiValue(home, next['custom:home'])).toEqual({line1: 'Rua das Flores 12', country: 'PT'});
    // Only the field the engine named, and only for that refusal.
    expect(toApiValue(other, next['custom:billing'])).toEqual(stored);
    expect(next.name).toBe('Site');
    expect(withoutUnkeptAddressParts([home, other], draft, [{field: 'custom:home', code: 'records.address_part_invalid', detail: 'd'}])).toBe(draft);
    expect(withoutUnkeptAddressParts([home, other], draft, [{field: 'name', code: 'records.address_part_unknown', detail: 'd'}])).toBe(draft);
    // The member reads it in their language, not the engine's detail.
    const message = issueMessage(refused[0] as (typeof refused)[number], id => `t:${id}`);
    expect(message).toBe('t:issue.records.address_part_unknown');
  });
});
