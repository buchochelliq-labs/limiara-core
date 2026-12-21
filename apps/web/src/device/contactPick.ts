// Pick from Contacts (guided create): the native shell shows the phone's
// own contact picker at `/api/device/contact-pick` and answers the one
// contact the member picked, with every part already checked. Nothing is
// saved by picking: the step's fields fill in, and the member edits and
// saves as usual. Every part is untrusted data and is shown as text.

export const contactPickPath = '/api/device/contact-pick';

/** A phone number or email address, with the label the phone shows ("mobile"). */
export type ContactEntry = {label: string; value: string};

/** A postal address, part by part, as the address field takes them. */
export type ContactAddress = {label: string; line1: string; postcode: string; locality: string; region: string; country: string};

export type PickedContact = {
  givenName: string;
  familyName: string;
  organisation: string;
  phones: ContactEntry[];
  emails: ContactEntry[];
  addresses: ContactAddress[];
};

export class ContactPickError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
  }
}

export type ContactPickClient = {
  /** Whether this device can pick from its contacts; false wherever the shell has no picker. */
  available(signal?: AbortSignal): Promise<boolean>;
  /** Shows the picker: the contact picked, or null when the member cancelled. */
  pick(): Promise<PickedContact | null>;
};

/** At most this many of each list are read, as the shell sends. */
const MOST_EACH = 10;

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function entries(value: unknown): ContactEntry[] {
  return (Array.isArray(value) ? value : []).slice(0, MOST_EACH).flatMap(item => {
    const body = record(item);
    const entry = text(body.value);
    return entry ? [{label: text(body.label), value: entry}] : [];
  });
}

/** The contact the shell answered, or null when the member cancelled or nothing usable came. */
export function pickedContactFromApi(value: unknown): PickedContact | null {
  const body = record(record(value).contact);
  if (Object.keys(body).length === 0) return null;
  const addresses = (Array.isArray(body.addresses) ? body.addresses : []).slice(0, MOST_EACH).flatMap(item => {
    const address = record(item);
    const parts = {label: text(address.label), line1: text(address.line1), postcode: text(address.postcode), locality: text(address.locality), region: text(address.region), country: text(address.country)};
    return parts.line1 || parts.postcode || parts.locality ? [parts] : [];
  });
  const contact = {givenName: text(body.givenName), familyName: text(body.familyName), organisation: text(body.organisation), phones: entries(body.phones), emails: entries(body.emails), addresses};
  const empty = !contact.givenName && !contact.familyName && !contact.organisation && contact.phones.length === 0 && contact.emails.length === 0 && addresses.length === 0;
  return empty ? null : contact;
}

/** The contact's full name: given then family name, or the organisation for a contact with neither. */
export function contactFullName(contact: PickedContact): string {
  return [contact.givenName, contact.familyName].filter(Boolean).join(' ') || contact.organisation;
}

export function createContactPickClient(fetcher: typeof fetch = fetch): ContactPickClient {
  return {
    async available(signal) {
      try {
        const response = await fetcher(contactPickPath, {signal, headers: {Accept: 'application/json'}});
        if (!response.ok) return false;
        return record(await response.json().catch(() => ({}))).available === true;
      } catch {
        return false;
      }
    },
    async pick() {
      const response = await fetcher(contactPickPath, {method: 'POST', headers: {Accept: 'application/json'}});
      const body = await response.json().catch(() => ({}));
      if (!response.ok) {
        const problem = record(body);
        throw new ContactPickError(text(problem.code) || 'contact_pick.failed', text(problem.detail));
      }
      return pickedContactFromApi(body);
    },
  };
}
