/**
 * What a contact picked from the phone (Pick from Contacts) fills in on a
 * guided create step, and what the member has typed that could already be
 * a record (matching while creating). Both read a step's fields by their
 * type and name only, never by a plugin's object names, so any step
 * asking for a person's or organisation's details is served alike:
 *
 * - a text field named like `first_name` or `given_name` takes the given
 *   name, one like `last_name`, `family_name` or `surname` the family
 *   name, one like `organisation` or `company` the organisation, and any
 *   other text field whose name ends in `name` (`client_name`) the full
 *   name;
 * - the record's own name, where the step asks for it, takes the full name;
 * - phone, email and address fields take the phone number, email address
 *   and postal address the member chose.
 */
import {contactFullName, type ContactAddress, type PickedContact} from '../device/contactPick';
import type {ObjectDescription, ObjectField} from './api';
import {toDraftValue, type DraftValue} from './formValues';

/** What a field holds of a person or organisation. */
export type ContactKind = 'given' | 'family' | 'organisation' | 'full' | 'phone' | 'email' | 'address';

/** The phone, email and address the member chose of the contact's. */
export type ContactChoice = {phone: string; email: string; address: ContactAddress | null};

/** A field's name without its plugin. */
function localName(apiName: string): string {
  const colon = apiName.indexOf(':');
  return colon < 0 ? apiName : apiName.slice(colon + 1);
}

/** What `field` holds of a contact, by its type and name; null when nothing. */
export function contactKind(field: ObjectField): ContactKind | null {
  if (field.type === 'phone') return 'phone';
  if (field.type === 'email') return 'email';
  if (field.type === 'address') return 'address';
  if (field.type !== 'text') return null;
  const name = localName(field.apiName).toLowerCase();
  if (/^(first|given|fore)_?name$|^forename$/.test(name)) return 'given';
  if (/^(last|family|sur)_?name$|^surname$/.test(name)) return 'family';
  if (/^(organi[sz]ation|company|business)(_?name)?$/.test(name)) return 'organisation';
  if (/(^|_)name$/.test(name)) return 'full';
  return null;
}

/** The step's fields a contact can fill in; `name` stands for the record's name when `recordName` is set. */
export function contactFields(object: ObjectDescription | undefined, fields: readonly string[], recordName: boolean): string[] {
  if (!object) return [];
  return fields.filter(name => name === 'name' ? recordName : (() => {
    const field = object.fields.find(item => item.apiName === name);
    return field !== undefined && contactKind(field) !== null;
  })());
}

/** The first of each of the contact's lists: what the step fills in until the member chooses another. */
export function firstChoice(contact: PickedContact): ContactChoice {
  return {phone: contact.phones[0]?.value ?? '', email: contact.emails[0]?.value ?? '', address: contact.addresses[0] ?? null};
}

/** An address as the address field's draft takes it. */
export function addressDraftValue(field: ObjectField, address: ContactAddress & Partial<Record<'line2' | 'building' | 'unit' | 'floor', string>>): DraftValue {
  const value: Record<string, string> = {};
  for (const part of ['line1', 'line2', 'building', 'unit', 'floor', 'postcode', 'locality', 'region', 'country'] as const) {
    const text = address[part];
    if (text) value[part] = text;
  }
  return toDraftValue(field, value);
}

/**
 * The draft values a contact gives a step's `fields` of `object`, leaving
 * out what the contact does not have. `only` limits them to some kinds,
 * when the member changes one choice.
 */
export function contactValues(object: ObjectDescription, fields: readonly string[], contact: PickedContact, choice: ContactChoice, recordName: boolean, only?: readonly ContactKind[]): Record<string, DraftValue> {
  const values: Record<string, DraftValue> = {};
  const full = contactFullName(contact);
  for (const name of fields) {
    if (name === 'name') {
      if (recordName && full && (!only || only.includes('full'))) values.name = full;
      continue;
    }
    const field = object.fields.find(item => item.apiName === name);
    const kind = field ? contactKind(field) : null;
    if (!field || !kind || (only && !only.includes(kind))) continue;
    if (kind === 'address') {
      if (choice.address) values[name] = addressDraftValue(field, choice.address);
      continue;
    }
    const text = {given: contact.givenName, family: contact.familyName, organisation: contact.organisation, full, phone: choice.phone, email: choice.email}[kind];
    if (text) values[name] = text;
  }
  return values;
}

/**
 * `draft` with a pick's `values` in, after the fields the last pick
 * filled (`filled`) are emptied: a new contact replaces the last one
 * whole, so none of its details stays beside another person's name. A
 * field the last pick filled is emptied even where the member has edited
 * it since, as it still holds that contact's details; a field no pick
 * filled keeps what the member typed.
 */
export function refill(object: ObjectDescription, draft: Readonly<Record<string, DraftValue>>, filled: readonly string[], values: Readonly<Record<string, DraftValue>>): Record<string, DraftValue> {
  const next: Record<string, DraftValue> = {...draft};
  for (const name of filled) {
    if (!(name in next)) continue;
    const field = object.fields.find(item => item.apiName === name);
    next[name] = field ? toDraftValue(field, undefined) : '';
  }
  return {...next, ...values};
}

/** What the member has typed for a new record that could already be one: a name, phone numbers and email addresses. */
export type MatchQuery = {name: string; phones: string[]; emails: string[]};

/** The fewest characters of a name searched for. */
const NAME_MIN = 2;
/** The fewest digits of a phone number searched for. */
const PHONE_MIN_DIGITS = 6;

/** What a record being made would match on, from its draft. */
export function matchQuery(object: ObjectDescription | undefined, draft: Readonly<Record<string, DraftValue>>): MatchQuery {
  const query: MatchQuery = {name: '', phones: [], emails: []};
  if (!object) return query;
  const text = (value: DraftValue | undefined) => typeof value === 'string' ? value.trim() : '';
  let given = '';
  let family = '';
  let full = text(draft.name);
  for (const [name, value] of Object.entries(draft)) {
    const field = object.fields.find(item => item.apiName === name);
    const kind = field ? contactKind(field) : null;
    const typed = text(value);
    if (!typed) continue;
    if (kind === 'given') given = typed;
    else if (kind === 'family') family = typed;
    else if ((kind === 'full' || kind === 'organisation') && !full) full = typed;
    else if (kind === 'phone' && typed.replace(/\D/g, '').length >= PHONE_MIN_DIGITS) query.phones.push(typed);
    else if (kind === 'email' && typed.includes('@')) query.emails.push(typed);
  }
  const composed = [given, family].filter(Boolean).join(' ');
  const name = composed || full;
  query.name = name.length >= NAME_MIN ? name : '';
  return query;
}

/** Whether a query has anything to look for. */
export function hasMatchQuery(query: MatchQuery): boolean {
  return query.name !== '' || query.phones.length > 0 || query.emails.length > 0;
}
