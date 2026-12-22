// Add to Contacts (ADR 0052): the native shell opens the phone's own New
// Contact screen at `/api/device/contacts/add`, filled with a record's
// name, phones, emails and address as the member reads them. The member
// saves it with Done or leaves with Cancel; the shell answers only which,
// and records a save in the audit trail. Nothing comes back from the
// address book. Outside the native shell there is no client.

export const contactAddPath = '/api/device/contacts/add';

/** An address, part by part, as the record keeps it. */
export type NewContactAddress = {line1: string; line2: string; postcode: string; locality: string; region: string; country: string};

/** What the New Contact screen is filled with, and the record it comes from. Never an organisation. */
export type NewContactRequest = {
  object: string;
  record: string;
  givenName: string;
  familyName: string;
  phones: string[];
  emails: string[];
  address: NewContactAddress | null;
};

/** Whether this device has the New Contact screen, and whether the open workspace allows it. */
export type ContactAddState = {available: boolean; on: boolean};

export class ContactAddError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
  }
}

export type ContactAddClient = {
  /** The device's and workspace's answer; unavailable and off when it cannot be asked. */
  state(signal?: AbortSignal): Promise<ContactAddState>;
  /** Opens the New Contact screen: `saved` once the member taps Done, else `cancelled`. */
  add(request: NewContactRequest): Promise<'saved' | 'cancelled'>;
};

function body(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

export function createContactAddClient(fetcher: typeof fetch = fetch): ContactAddClient {
  return {
    async state(signal) {
      try {
        const response = await fetcher(contactAddPath, {signal, headers: {Accept: 'application/json'}});
        if (!response.ok) return {available: false, on: false};
        const answer = body(await response.json().catch(() => ({})));
        const available = answer.available === true;
        return {available, on: available && answer.on === true};
      } catch {
        return {available: false, on: false};
      }
    },
    async add(request) {
      const response = await fetcher(contactAddPath, {method: 'POST', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify(request)});
      const answer = body(await response.json().catch(() => ({})));
      if (!response.ok) {
        const code = typeof answer.code === 'string' ? answer.code : 'contacts_add.failed';
        throw new ContactAddError(code, typeof answer.detail === 'string' ? answer.detail : '');
      }
      return answer.result === 'saved' ? 'saved' : 'cancelled';
    },
  };
}
