/**
 * Add to Contacts on a record's page (ADR 0052 §1): what the phone's New
 * Contact screen is filled with, found from the object's metadata alone,
 * so no plugin's object is named here, and the button that opens it.
 *
 * - The name: the record's text fields named like `first_name` and
 *   `last_name` (as Pick from Contacts reads them, `contactKind`), else a
 *   text field named like `client_name`, else the record's own name.
 * - The record's own phone and email fields, in field order, at most five
 *   of each, and its first address.
 * - Only what the member can read: a field they may not read is passed
 *   over, and a masked value is no value. Nothing else is copied: no
 *   organisation, notes, custom fields or link to the record.
 *
 * The button shows only inside the native shell on a phone that has the
 * New Contact screen, while the workspace allows it, for a record with a
 * readable name and a phone or email. The shell checks all of it again.
 */
import {AddressBook} from '@phosphor-icons/react';
import {createContext, useContext, useEffect, useState} from 'react';
import {Button} from '../components/ui';
import {ContactAddError, createContactAddClient, type ContactAddClient, type NewContactAddress, type NewContactRequest} from '../device/contactAdd';
import {inDeviceShell} from '../device/session';
import {useT, type MessageId} from '../i18n';
import {readAddress} from './address';
import {canReadField, type ObjectDescription, type ObjectRecord} from './api';
import {contactKind} from './contactFill';

/** The most phones, and the most emails, the screen is filled with. */
export const CONTACT_EXPORT_MOST = 5;

/** The most characters of a given name, and of a family name: the shell's limit, a record name's (ADR 0052 §3). */
export const CONTACT_EXPORT_NAME_MAX = 255;

/** The phone's New Contact screen: the native shell's, and none in a browser. Tests give their own. */
export const ContactAddContext = createContext<ContactAddClient | null>(inDeviceShell() ? createContactAddClient() : null);

/** Readable text: a string with something in it, and not a mask (`••••`); a masked value is an object, never a string. */
function readable(value: unknown): string {
  if (typeof value !== 'string') return '';
  return value.trim() === '' || /^[•\s]+$/.test(value) ? '' : value;
}

/** What the New Contact screen is filled with from `record`; null when it has no readable name, or no phone or email. */
export function contactFromRecord(object: ObjectDescription, record: ObjectRecord): NewContactRequest | null {
  if (record.isDeleted) return null;
  const fields = object.fields.filter(canReadField);
  const first = (kind: ReturnType<typeof contactKind>) => {
    for (const field of fields) {
      if (contactKind(field) !== kind) continue;
      const value = readable(record.values[field.apiName]);
      if (value) return value;
    }
    return '';
  };
  let givenName = first('given');
  let familyName = first('family');
  if (!givenName && !familyName) {
    givenName = first('full') || readable(record.name);
    familyName = '';
  }
  const all = (type: 'phone' | 'email') => [...new Set(fields
    .filter(field => field.type === type)
    .map(field => readable(record.values[field.apiName]))
    .filter(Boolean))].slice(0, CONTACT_EXPORT_MOST);
  const phones = all('phone');
  const emails = all('email');
  let address: NewContactAddress | null = null;
  for (const field of fields) {
    if (field.type !== 'address') continue;
    const stored = readAddress(record.values[field.apiName]);
    if (!stored) continue;
    const parts = {line1: stored.line1 ?? '', line2: stored.line2 ?? '', postcode: stored.postcode ?? '', locality: stored.locality ?? '', region: stored.region ?? '', country: stored.country ?? ''};
    if (Object.values(parts).some(Boolean)) { address = parts; break; }
  }
  if (!givenName && !familyName) return null;
  // The shell refuses a longer part, so the button is not offered for it.
  if ([givenName, familyName].some(part => [...part].length > CONTACT_EXPORT_NAME_MAX)) return null;
  if (phones.length === 0 && emails.length === 0) return null;
  return {object: object.apiName, record: record.id, givenName, familyName, phones, emails, address};
}

/** Whether the phone has the New Contact screen and the open workspace allows it, asked once per page. */
function useContactAdd(): ContactAddClient | null {
  const client = useContext(ContactAddContext);
  const [allowed, setAllowed] = useState(false);
  useEffect(() => {
    setAllowed(false);
    if (!client) return;
    const controller = new AbortController();
    client.state(controller.signal)
      .then(state => { if (!controller.signal.aborted) setAllowed(state.available && state.on); })
      .catch(() => undefined);
    return () => controller.abort();
  }, [client]);
  return allowed ? client : null;
}

/** The message key a refusal or failure shows. */
function problemKey(error: unknown): MessageId {
  const code = error instanceof ContactAddError ? error.code : '';
  if (code === 'contacts_add.off') return 'add_to_contacts.record.off';
  if (code === 'contacts_add.value_not_on_record' || code === 'contacts_add.record_unavailable') return 'add_to_contacts.record.not_on_record';
  if (code === 'contacts_add.busy') return 'add_to_contacts.record.busy';
  if (code === 'contacts_add.not_recorded') return 'add_to_contacts.record.not_recorded';
  return 'add_to_contacts.record.failed';
}

/**
 * **Add to Contacts** for a record's page header, when every condition
 * holds; nothing otherwise. Says what happened through `onNotice`, and a
 * refusal or failure through `onError`.
 */
export function AddToContactsButton({object, record, onNotice, onError}: {object: ObjectDescription; record: ObjectRecord; onNotice: (message: string) => void; onError: (message: string) => void}) {
  const client = useContactAdd();
  const t = useT();
  const [adding, setAdding] = useState(false);
  const contact = contactFromRecord(object, record);
  if (!client || !contact) return null;
  const add = async () => {
    onError('');
    onNotice('');
    setAdding(true);
    try {
      const result = await client.add(contact);
      onNotice(result === 'saved' ? t('add_to_contacts.record.saved', {name: [contact.givenName, contact.familyName].filter(Boolean).join(' ')}) : t('add_to_contacts.record.cancelled'));
    } catch (reason) {
      onError(t(problemKey(reason)));
    } finally {
      setAdding(false);
    }
  };
  return <Button variant="secondary" disabled={adding} aria-busy={adding || undefined} onClick={() => void add()}>
    <AddressBook aria-hidden="true" weight="bold" />{adding ? t('add_to_contacts.record.adding') : t('add_to_contacts.record.button')}
  </Button>;
}
