// Who a record's page calls: the record's own first phone number the member
// can read, or else the first record it points to that has one (a job's
// customer, for example), or else the first those point to (a visit's job's
// customer). Found from metadata alone, so no object is named
// here, and only through the objects API as the member: a related record
// the member cannot read is skipped, never shown.

import {useEffect, useState} from 'react';
import {canReadField, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';

/** A stored phone number as a `tel:` link, keeping the international `+` and the digits; null when there are none. */
export function telHref(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const digits = value.replace(/[^+\d]/g, '').replace(/(?!^)\+/g, '');
  return /\d/.test(digits) ? `tel:${digits}` : null;
}

/** The record's first phone number the member can read, as a link. */
export function ownPhone(object: ObjectDescription, record: ObjectRecord): {href: string; field: ObjectField} | null {
  for (const field of object.fields) {
    if (field.type !== 'phone' || !canReadField(field)) continue;
    const href = telHref(record.values[field.apiName]);
    if (href) return {href, field};
  }
  return null;
}

/** A record this one points to, through a field the member can read. */
export type RelatedTarget = {field: ObjectField; objectApiName: string; id: string; name: string};

const referenceTypes: ReadonlySet<ObjectField['type']> = new Set(['lookup', 'master_detail', 'related_to']);

/** How many related records a page looks at for a phone number, at most: the record's own, and again those they point to. */
export const RELATED_CALL_LIMIT = 3;

/** The records this one points to, in field order, that a Call could reach. */
export function relatedTargets(object: ObjectDescription, record: ObjectRecord): RelatedTarget[] {
  const targets: RelatedTarget[] = [];
  for (const field of object.fields) {
    if (!referenceTypes.has(field.type) || !canReadField(field)) continue;
    const id = record.values[field.apiName];
    if (typeof id !== 'string' || id === '') continue;
    // A related-to value names its object only when the member can read the target.
    const objectApiName = field.type === 'related_to' ? record.relatedObjects?.[id] : field.referenceObject;
    if (!objectApiName) continue;
    targets.push({field, objectApiName, id, name: record.related[id] ?? ''});
    if (targets.length === RELATED_CALL_LIMIT) break;
  }
  return targets;
}

/** What the page's Call button dials, and whose number it is. */
export type CallTarget = {href: string; name: string; own: boolean};

/**
 * The page's call target: the record's own phone at once, otherwise the
 * first related record with one, or the first record those point to that
 * has one, looked up as the member. Anything the
 * member may not read, or that fails to load, is passed over.
 */
export function useCallTarget(client: ObjectsClient, object: ObjectDescription | undefined, record: ObjectRecord | undefined): CallTarget | null {
  const [related, setRelated] = useState<CallTarget | null>(null);
  const own = object && record ? ownPhone(object, record) : null;
  const key = object && record && !own ? relatedTargets(object, record).map(target => `${target.objectApiName}/${target.id}`).join(',') : '';

  useEffect(() => {
    setRelated(null);
    if (!object || !record || !key) return;
    const controller = new AbortController();
    void (async () => {
      let targets = relatedTargets(object, record);
      const looked = new Set([record.id]);
      // Only a record found without a number is looked behind, and only once.
      for (const last of [false, true]) {
        const behind: RelatedTarget[] = [];
        for (const target of targets) {
          if (looked.has(target.id)) continue;
          looked.add(target.id);
          try {
            const [description, found] = await Promise.all([
              client.describe(target.objectApiName, controller.signal),
              client.getRecord(target.objectApiName, target.id, controller.signal),
            ]);
            if (controller.signal.aborted) return;
            const phone = ownPhone(description, found);
            if (phone) { setRelated({href: phone.href, name: found.name || target.name, own: false}); return; }
            if (!last) behind.push(...relatedTargets(description, found));
          } catch {
            if (controller.signal.aborted) return;
            // Not readable, gone or offline: try the next one.
          }
        }
        targets = behind.slice(0, RELATED_CALL_LIMIT);
      }
    })();
    return () => controller.abort();
    // The targets are fully described by the key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, key]);

  if (own && record) return {href: own.href, name: record.name, own: true};
  return related;
}
