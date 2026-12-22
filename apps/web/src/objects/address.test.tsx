import {renderToStaticMarkup} from 'react-dom/server';
import {describe, expect, it} from 'vitest';
import {createFixtureObjectsClient, fieldTypes, formatValue, type ObjectDescription, type ObjectField} from './api';
import {AddressDisplay, AddressInput} from './AddressField';
import {
  addressApiValue, addressDraft, addressFormat, addressFormats, addressLines, addressText, COUNTRY_CODES, countryName,
  countryFromLocale, countryOptions, draftPart, linkSafe, mapsDirectionsUrl, mapsWebUrl, readAddress, withDraftPart, withTypedPart,
} from './address';
import {LanguageProvider, loadMessages} from '../i18n';
import {RecordForm} from './ObjectPages';
import {toApiValue, toDraftValue} from './formValues';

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
    expect(toDraftValue(home, cupertino)).toEqual(['1 Infinite Loop', '', 'Cupertino', 'CA', '95014', 'US', '37.3318', '-122.0312', '', '', '', '', '']);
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
    expect(labels(markup)).toEqual(expect.arrayContaining(['Nome do edifício ou da casa', 'Andar', 'Fração']));
    expect(markup).toContain('Referência do imóvel');
  });

  it('drafts the new parts after the old ones, so a kept draft still reads', () => {
    const draft = toDraftValue(home, {...flores, ...uprn}) as string[];
    expect(draft).toEqual(['Rua das Flores 12', '', 'Lisboa', '', '1100-148', 'PT', '', '', 'Edifício Aurora', 'Esq', '3.º', 'uprn', '100023336956']);
    expect(toApiValue(home, draft)).toEqual({...flores, ...uprn});
    // A draft kept before the parts existed.
    const old = ['1 Main St', '', 'Springfield', '', '', 'US', '', ''];
    expect(draftPart(old, 'unit')).toBe('');
    expect(toApiValue(home, old)).toEqual({line1: '1 Main St', locality: 'Springfield', country: 'US'});
    expect(toApiValue(home, withDraftPart(old, 'unit', ' Apt 4 '))).toEqual({line1: '1 Main St', locality: 'Springfield', country: 'US', unit: 'Apt 4'});
  });

  it('keeps a property reference only with a known type and by its rule', () => {
    expect(readAddress({line1: 'x', ...uprn})).toEqual({line1: 'x', ...uprn});
    for (const bad of [
      {reference: '100023336956'},
      {reference_type: 'uprn'},
      {reference_type: 'parcel', reference: '1'},
      {reference_type: 'uprn', reference: '1234567890123'},
      {reference_type: 'uprn', reference: '12a'},
      {reference_type: 'uprn', reference: '１２'},
      {reference_type: 'uprn', reference: 12},
      {reference_type: 'uprn', reference: '<img src=x>'},
    ]) expect(readAddress({line1: 'x', ...bad})).toEqual({line1: 'x'});
  });

  it('clears the reference when the street or the door is typed over, and not otherwise', () => {
    const draft = addressDraft({...cottage, ...uprn});
    for (const name of ['line1', 'building', 'unit', 'floor'] as const) {
      const next = withTypedPart(draft, name, 'changed');
      expect(draftPart(next, name)).toBe('changed');
      expect([draftPart(next, 'reference_type'), draftPart(next, 'reference')]).toEqual(['', '']);
    }
    for (const name of ['line2', 'locality', 'region', 'postcode', 'latitude'] as const) {
      expect(draftPart(withTypedPart(draft, name, 'changed'), 'reference')).toBe('100023336956');
    }
    // Typing the same text changes nothing.
    expect(draftPart(withTypedPart(draft, 'unit', 'Flat 2'), 'reference')).toBe('100023336956');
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
    expect(new URL(mapsWebUrl(flores) ?? '').searchParams.get('q')).toBe('Edifício Aurora, Rua das Flores 12, 3.º, Esq, Lisboa, 1100-148, PT');
    expect(new URL(mapsDirectionsUrl(flores) ?? '').searchParams.get('daddr')).toBe('Edifício Aurora, Rua das Flores 12, 3.º, Esq, Lisboa, 1100-148, PT');
    const hostile = new URL(mapsWebUrl({unit: 'B&ll=0,0#x', line1: 'x', reference_type: 'uprn', reference: '1'}) ?? '');
    expect([...hostile.searchParams.keys()]).toEqual(['q']);
    expect(hostile.hash).toBe('');
  });
});
