import {useId, useRef, useState, type ReactNode} from 'react';
import {MapPin, WarningCircle} from '@phosphor-icons/react';
import {
  ADDRESS_DRAFT_KEYS, ADDRESS_MAX_CHARS, addressFormat, COUNTRY_CODES, addressLines, addressMessages, countryOptions, draftPart, draftReference,
  isBlankDraft, isMaskedValue, withoutCarried, mapsWebUrl, readAddress, withDraftPart, withoutReference, withTypedPart, type AddressPart, type DoorPart,
} from './address';
import {Button} from '../components/ui';
import {useT, type MessageId} from '../i18n';
import {AddressFinder} from '../workspace/AddressFinder';
import type {FoundAddress} from '../workspace/addressLookup';

/**
 * An address in a record form (ADR 0041): the country first, since it
 * decides how the other parts are ordered and labelled, then the parts in
 * that country's order, then the optional map position. The parts kept are
 * the same in every country, the building, unit and floor among them (ADR
 * 0053 §3).
 *
 * A property reference (ADR 0053 §4) is shown as text when the address has
 * one: the member cannot type it, only clear it, and changing any part
 * that names the property (every text part and the country, not the map
 * position) clears it. A polite live region says when it is cleared, and
 * Clear moves focus to the first part, since its button is then gone.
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
 * member to check, keeping a second line they typed and dropping the
 * building, unit, floor, map position and property reference kept for the
 * old address. `find` false leaves it
 * out, where the owner offers its own.
 */
export function AddressInput({label, value, required = false, error, locale, defaultCountry, countryChosen: chosenByOwner, onCountryChosen, position = true, find = true, onChange}: {label: string; value: unknown; required?: boolean; error?: string; locale?: string; defaultCountry?: string; countryChosen?: boolean; onCountryChosen?: () => void; position?: boolean; find?: boolean; onChange: (draft: string[]) => void}) {
  const id = useId();
  const t = useT();
  const [chosenHere, setChosenHere] = useState(false);
  const [referenceCleared, setReferenceCleared] = useState(false);
  const fields = useRef<HTMLFieldSetElement>(null);
  const countryChosen = chosenByOwner ?? chosenHere;
  const errorId = error ? `${id}-error` : undefined;
  const blank = isBlankDraft(value);
  const fallback = !countryChosen && blank && defaultCountry && COUNTRY_CODES.includes(defaultCountry) ? defaultCountry : '';
  const country = draftPart(value, 'country') || fallback;
  // Every change goes through here, so losing the reference is always said.
  const emit = (next: string[]) => {
    setReferenceCleared(draftReference(value) !== null && draftReference(next) === null);
    onChange(next);
  };
  const write = (name: Exclude<typeof ADDRESS_DRAFT_KEYS[number], 'country' | 'extra'>, text: string) =>
    emit(withTypedPart(fallback ? withDraftPart(value, 'country', fallback) : value, name, text));
  const format = addressFormat(country);
  const fill = (found: FoundAddress) => {
    let next: unknown = value;
    for (const name of ['line1', 'postcode', 'locality', 'region'] as const) next = withDraftPart(next, name, found[name] ?? '');
    // A map position kept for the old address is not the new one's: directions would go there.
    for (const name of ['latitude', 'longitude'] as const) next = withDraftPart(next, name, '');
    // Nor are its building, unit, floor and property reference, or a part carried for it. An address of the workspace's own brings its door and second line.
    for (const name of ['building', 'unit', 'floor'] as const) next = withDraftPart(next, name, found[name] ?? '');
    if (found.line2 !== undefined) next = withDraftPart(next, 'line2', found.line2);
    next = withoutCarried(withoutReference(next));
    if (found.country && COUNTRY_CODES.includes(found.country)) {
      next = withDraftPart(next, 'country', found.country);
      setChosenHere(true);
      onCountryChosen?.();
    } else if (fallback) next = withDraftPart(next, 'country', fallback);
    emit(next as string[]);
  };
  const reference = draftReference(value);
  const invalid = error ? true : undefined;
  const control = error ? 'ui-field__control ui-field__control--error' : 'ui-field__control';
  const part = (name: AddressPart) => {
    const inputId = `${id}-${name}`;
    const needed = format.required.includes(name);
    return <div key={name} className="ui-field object-address__part">
      <label className="ui-field__label" htmlFor={inputId}>{isDoorPart(name) ? t(doorLabels[name]) : addressMessages[format.labels[name]]}</label>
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
  const clearReference = () => {
    emit(withoutReference(value));
    // The button unmounts with the reference: focus goes to the first part, not to the page.
    fields.current?.querySelector<HTMLInputElement>('.object-address-input__row input')?.focus();
  };
  return <fieldset ref={fields} className="object-address-input" aria-describedby={errorId} data-country={country || undefined}>
    <legend>{label}{required && <span aria-hidden="true"> *</span>}</legend>
    {find && <AddressFinder onFound={fill} />}
    <div className="ui-field">
      <label className="ui-field__label" htmlFor={`${id}-country`}>{addressMessages.country}</label>
      <select id={`${id}-country`} className={`${control} ui-field__select`} autoComplete="country" aria-invalid={invalid} aria-describedby={errorId} value={country} onChange={event => { setChosenHere(true); onCountryChosen?.(); emit(withTypedPart(value, 'country', event.target.value)); }}>
        <option value="">{addressMessages.noCountry}</option>
        {countryOptions(locale).map(option => <option key={option.code} value={option.code}>{option.name}</option>)}
      </select>
    </div>
    {format.rows.map(row => <div key={row.join('-')} className="object-address-input__row">{row.map(part)}</div>)}
    {reference && <div className="object-address-input__reference" role="group" aria-labelledby={`${id}-reference`} aria-describedby={`${id}-reference-help`}>
      <span className="ui-field__label" id={`${id}-reference`}>{t('address.reference.label')}</span>
      <span className="object-address-input__reference-value">{referenceTypeLabel(t, reference.type)} {reference.reference}</span>
      <Button type="button" variant="secondary" onClick={clearReference}>{t('address.reference.clear')}</Button>
      <span className="ui-field__description" id={`${id}-reference-help`}>{t('address.reference.help')}</span>
    </div>}
    <span className="sr-only" role="status" aria-live="polite">{referenceCleared && !reference ? t('address.reference.cleared') : ''}</span>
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

const doorLabels: Record<DoorPart, MessageId> = {building: 'address.building', unit: 'address.unit', floor: 'address.floor'};
const referenceTypeLabels: Readonly<Record<string, MessageId>> = {uprn: 'address.reference_type.uprn'};

function isDoorPart(name: AddressPart): name is DoorPart {
  return name === 'building' || name === 'unit' || name === 'floor';
}

/** A reference type's name, or the type as it is stored when this client does not know it: text, like any value. */
function referenceTypeLabel(t: ReturnType<typeof useT>, type: string): string {
  const id = Object.hasOwn(referenceTypeLabels, type) ? referenceTypeLabels[type] : undefined;
  return id ? t(id) : type;
}

const autoComplete: Record<AddressPart, string> = {
  building: 'off',
  unit: 'off',
  floor: 'off',
  line1: 'address-line1',
  line2: 'address-line2',
  locality: 'address-level2',
  region: 'address-level1',
  postcode: 'postal-code',
};

/**
 * A stored address as its country writes it, with a link that opens it in
 * Maps in a new tab, and its property reference under it when it has one.
 * A masked value shows its mask and no link: a link is only ever built
 * from an address the member can read.
 */
export function AddressDisplay({value, locale, empty}: {value: unknown; locale?: string; empty: ReactNode}) {
  const id = useId();
  const t = useT();
  if (isMaskedValue(value)) return <span className="object-address--masked" title={addressMessages.hidden}>{value.masked}</span>;
  const address = readAddress(value);
  if (!address) return <>{empty}</>;
  const url = mapsWebUrl(address);
  return <div className="object-address">
    <address className="object-address__lines">{addressLines(address, locale).map((line, index) => <span key={index} className="object-address__line">{line}</span>)}</address>
    {address.reference_type && address.reference && <span className="object-address__reference">{t('address.reference.value', {type: referenceTypeLabel(t, address.reference_type), reference: address.reference})}</span>}
    {url && <>
      <a className="object-address__maps" href={url} target="_blank" rel="noopener noreferrer" aria-describedby={`${id}-new-tab`}>
        <MapPin aria-hidden="true" weight="fill" />{addressMessages.openInMaps}
      </a>
      <span id={`${id}-new-tab`} hidden>{addressMessages.openInMapsLabel}</span>
    </>}
  </div>;
}
