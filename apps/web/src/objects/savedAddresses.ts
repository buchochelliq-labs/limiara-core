import {addressLines, readAddress, type AddressValue} from './address';
import type {ObjectsClient} from './api';
import {isOnStreet, words} from '../workspace/houseNumber';
import type {FindSavedAddresses, SavedAddress} from '../workspace/savedAddresses';

/** The most addresses offered, and the most records read to find them. */
const MOST_SAVED = 5;
const RECORDS_PER_OBJECT = 5;
const MOST_RECORDS = 15;
/** The most characters global search takes. */
const MOST_SEARCH_CHARS = 200;

/** Whether an address is on `street` in `locality`: its first line names that street, and the towns are the same. */
function isOn(address: AddressValue, street: string, locality: string): boolean {
  return isOnStreet(address.line1 ?? '', street, address.country ?? '')
    && words(address.locality ?? '').join(' ') === words(locality).join(' ');
}

/**
 * The addresses saved on a street, for any object with an address field:
 * global search (ADR 0020) finds the records, and each is then read as the
 * member. Both go through the engine, so sharing, field permissions and
 * the workspace's bounds hold, and an address the member may not see is
 * neither matched nor shown. It works the same on a phone's own workspace.
 * The same address on several records is offered once.
 */
export function savedAddressesFrom(client: ObjectsClient, locale?: string): FindSavedAddresses {
  return async (street, locality, signal) => {
    if (!street || !locality) return [];
    const groups = await client.search(`${street} ${locality}`.slice(0, MOST_SEARCH_CHARS), {limit: RECORDS_PER_OBJECT}, signal);
    const hits = groups.flatMap(group => group.records.map(({id}) => ({object: group.object, id}))).slice(0, MOST_RECORDS);
    const fields = new Map(await Promise.all([...new Set(hits.map(hit => hit.object))].map(async object => {
      // An object that cannot be described gives none, and the others still do.
      const described = await client.describe(object, signal).catch(() => null);
      return [object, (described?.fields ?? []).filter(field => field.type === 'address').map(field => field.apiName)] as const;
    })));
    // One that is gone or closed to the member by now is left out, not a failure.
    const records = await Promise.all(hits.filter(hit => (fields.get(hit.object) ?? []).length > 0)
      .map(async hit => ({object: hit.object, record: await client.getRecord(hit.object, hit.id, signal).catch(() => null)})));
    const saved = new Map<string, SavedAddress>();
    for (const {object, record} of records) {
      for (const field of record ? fields.get(object) ?? [] : []) {
        const address = readAddress(record?.values[field]);
        if (!record || !address || !isOn(address, street, locality)) continue;
        const {line1 = '', line2 = '', postcode = '', locality: town = '', region = '', country = '', building = '', unit = '', floor = ''} = address;
        const lines = addressLines(address, locale);
        // The country is the last line, and the street's own.
        const text = (address.country ? lines.slice(0, -1) : lines).join(', ');
        const key = words(text).join(' ');
        if (!saved.has(key)) saved.set(key, {record: record.name, text, address: {line1, line2, postcode, locality: town, region, country, building, unit, floor}});
      }
    }
    return [...saved.values()].slice(0, MOST_SAVED);
  };
}
