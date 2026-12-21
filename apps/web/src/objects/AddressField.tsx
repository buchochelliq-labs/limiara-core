import {useId, useState, type ReactNode} from 'react';
import {MapPin, WarningCircle} from '@phosphor-icons/react';
import {
  ADDRESS_DRAFT_KEYS, ADDRESS_MAX_CHARS, addressFormat, COUNTRY_CODES, addressLines, addressMessages, countryOptions, draftPart,
  isMaskedValue, mapsWebUrl, readAddress, withDraftPart, type AddressPart,
} from './address';
import {AddressFinder} from '../workspace/AddressFinder';
import type {FoundAddress} from '../workspace/addressLookup';

/**
 * An address in a record form (ADR 0041): the country first, since it
 * decides how the other parts are ordered and labelled, then the parts in
 * that country's order, then the optional map position. The parts kept are
 * the same in every country.
 *
 * `defaultCountry` is shown while nothing is typed and the member has not
 * chosen a country, and is kept with the first part they type. Whether they
 * chose one is kept by the input, or by its owner through `countryChosen`
 * and `onCountryChosen` when the input may be unmounted and shown again.
 * `position` false leaves the map position out; a position already in the
 * value stays.
 *
 * Above the parts, the phone's address lookup finds the address as the
 * member types (ADR 0046 §4.3); it shows only in the device app, online,
 * while the workspace has it on. A found address fills the parts in for the
 * member to check, keeping a second line they typed and dropping a map
 * position kept for the old address. `find` false leaves it
 * out, where the owner offers its own.
 */
export function AddressInput({label, value, required = false, error, locale, defaultCountry, countryChosen: chosenByOwner, onCountryChosen, position = true, find = true, onChange}: {label: string; value: unknown; required?: boolean; error?: string; locale?: string; defaultCountry?: string; countryChosen?: boolean; onCountryChosen?: () => void; position?: boolean; find?: boolean; onChange: (draft: string[]) => void}) {
  const id = useId();
  const [chosenHere, setChosenHere] = useState(false);
  const countryChosen = chosenByOwner ?? chosenHere;
  const errorId = error ? `${id}-error` : undefined;
  const blank = ADDRESS_DRAFT_KEYS.every(key => draftPart(value, key).trim() === '');
  const fallback = !countryChosen && blank && defaultCountry && COUNTRY_CODES.includes(defaultCountry) ? defaultCountry : '';
  const country = draftPart(value, 'country') || fallback;
  const write = (name: Exclude<typeof ADDRESS_DRAFT_KEYS[number], 'country'>, text: string) =>
    onChange(withDraftPart(fallback ? withDraftPart(value, 'country', fallback) : value, name, text));
  const format = addressFormat(country);
  const fill = (found: FoundAddress) => {
    let next: unknown = value;
    for (const name of ['line1', 'postcode', 'locality', 'region'] as const) next = withDraftPart(next, name, found[name] ?? '');
    // A map position kept for the old address is not the new one's: directions would go there.
    for (const name of ['latitude', 'longitude'] as const) next = withDraftPart(next, name, '');
    if (found.country && COUNTRY_CODES.includes(found.country)) {
      next = withDraftPart(next, 'country', found.country);
      setChosenHere(true);
      onCountryChosen?.();
    } else if (fallback) next = withDraftPart(next, 'country', fallback);
    onChange(next as string[]);
  };
  const invalid = error ? true : undefined;
  const control = error ? 'ui-field__control ui-field__control--error' : 'ui-field__control';
  const part = (name: AddressPart) => {
    const inputId = `${id}-${name}`;
    const needed = format.required.includes(name);
    return <div key={name} className="ui-field object-address__part">
      <label className="ui-field__label" htmlFor={inputId}>{addressMessages[format.labels[name]]}</label>
      <input
        id={inputId}
        className={control}
        name={name}
        autoComplete={autoComplete[name]}
        maxLength={ADDRESS_MAX_CHARS[name]}
        aria-required={needed || undefined}
        aria-invalid={invalid}
        aria-describedby={errorId}
        value={draftPart(value, name)}
        onChange={event => write(name, event.target.value)}
      />
    </div>;
  };
  return <fieldset className="object-address-input" aria-describedby={errorId} data-country={country || undefined}>
    <legend>{label}{required && <span aria-hidden="true"> *</span>}</legend>
    {find && <AddressFinder onFound={fill} />}
    <div className="ui-field">
      <label className="ui-field__label" htmlFor={`${id}-country`}>{addressMessages.country}</label>
      <select id={`${id}-country`} className={`${control} ui-field__select`} autoComplete="country" aria-invalid={invalid} aria-describedby={errorId} value={country} onChange={event => { setChosenHere(true); onCountryChosen?.(); onChange(withDraftPart(value, 'country', event.target.value)); }}>
        <option value="">{addressMessages.noCountry}</option>
        {countryOptions(locale).map(option => <option key={option.code} value={option.code}>{option.name}</option>)}
      </select>
    </div>
    {format.rows.map(row => <div key={row.join('-')} className="object-address-input__row">{row.map(part)}</div>)}
    {position && <fieldset className="object-address-input__position" aria-describedby={`${id}-position-help`}>
      <legend>{addressMessages.coordinates}</legend>
      <span className="ui-field__description" id={`${id}-position-help`}>{addressMessages.coordinatesHelp}</span>
      <div className="object-address-input__row">
        {(['latitude', 'longitude'] as const).map(name => <div key={name} className="ui-field object-address__part">
          <label className="ui-field__label" htmlFor={`${id}-${name}`}>{addressMessages[name]}</label>
          <input id={`${id}-${name}`} className={control} type="number" step="any" min={name === 'latitude' ? -90 : -180} max={name === 'latitude' ? 90 : 180} inputMode="decimal" aria-invalid={invalid} aria-describedby={errorId} value={draftPart(value, name)} onChange={event => write(name, event.target.value)} />
        </div>)}
      </div>
    </fieldset>}
    {error && <span className="ui-field__error" id={errorId}><WarningCircle aria-hidden="true" weight="fill" />{error}</span>}
  </fieldset>;
}

const autoComplete: Record<AddressPart, string> = {
  line1: 'address-line1',
  line2: 'address-line2',
  locality: 'address-level2',
  region: 'address-level1',
  postcode: 'postal-code',
};

/**
 * A stored address as its country writes it, with a link that opens it in
 * Maps in a new tab. A masked value shows its mask and no link: a link is
 * only ever built from an address the member can read.
 */
export function AddressDisplay({value, locale, empty}: {value: unknown; locale?: string; empty: ReactNode}) {
  const id = useId();
  if (isMaskedValue(value)) return <span className="object-address--masked" title={addressMessages.hidden}>{value.masked}</span>;
  const address = readAddress(value);
  if (!address) return <>{empty}</>;
  const url = mapsWebUrl(address);
  return <div className="object-address">
    <address className="object-address__lines">{addressLines(address, locale).map((line, index) => <span key={index} className="object-address__line">{line}</span>)}</address>
    {url && <>
      <a className="object-address__maps" href={url} target="_blank" rel="noopener noreferrer" aria-describedby={`${id}-new-tab`}>
        <MapPin aria-hidden="true" weight="fill" />{addressMessages.openInMaps}
      </a>
      <span id={`${id}-new-tab`} hidden>{addressMessages.openInMapsLabel}</span>
    </>}
  </div>;
}
