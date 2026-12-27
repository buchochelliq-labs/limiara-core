// Who a record's page calls. A plugin may say whom for its own objects (ADR
// 0041 §8): the engine then answers, as for a card that shows the record,
// and nothing else is tried. For any other object it is the record's own
// first phone number the member can read, or else that of the first record
// it points to that has one. That is found from metadata alone, so no object
// is named here, and only through the objects API as the member: a related
// record the member cannot read is skipped, never shown.

import {useEffect, useState} from 'react';
import {canReadField, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectRecord, type ObjectsClient} from './api';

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

/** How many related records a page looks at for a phone number, at most. */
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

/** What the page's Call button dials, and whose number it is: a name, or the number when no name may be read. */
export type CallTarget = {href: string; name: string; own: boolean};

/** Objects no plugin says whom to call for, by client: asked about once. */
const undeclared = new WeakMap<ObjectsClient, Set<string>>();

/**
 * Whom a plugin says to call for this record: `undefined` when none says,
 * so the page finds a number itself, and `null` while asking, when there is
 * nobody, and when that is not known.
 */
function useDeclaredCall(client: ObjectsClient, object: ObjectDescription | undefined, record: ObjectRecord | undefined): CallTarget | null | undefined {
  const [answer, setAnswer] = useState<{key: string; target: CallTarget | null | undefined} | null>(null);
  // Only a plugin's own object has a plugin to say.
  const apiName = object && record && object.origin === 'plugin' && client.recordCall && !undeclared.get(client)?.has(object.apiName) ? object.apiName : undefined;
  const id = record?.id;
  const key = apiName ? `${apiName}/${id}/${record?.version}` : '';
  useEffect(() => {
    if (!apiName || !id || !client.recordCall) return;
    const controller = new AbortController();
    const none = () => {
      undeclared.set(client, (undeclared.get(client) ?? new Set()).add(apiName));
      setAnswer({key, target: undefined});
    };
    client.recordCall(apiName, id, controller.signal).then(({declared, call}) => {
      if (controller.signal.aborted) return;
      if (!declared) { none(); return; }
      const href = telHref(call?.number);
      setAnswer({key, target: call && href ? {href, name: call.name ?? call.number, own: false} : null});
    }, (error: unknown) => {
      if (controller.signal.aborted) return;
      // A server from before the route has nobody to say, and its 404 has no code. One
      // with a code is about this record, or the workspace, and no other failure is an answer.
      if (error instanceof ObjectsApiError && error.reason === 'missing' && error.code === '') none();
      else setAnswer({key, target: null});
    });
    return () => controller.abort();
  }, [client, apiName, id, key]);
  if (!apiName) return undefined;
  return answer?.key === key ? answer.target : null;
}

/**
 * The page's call target: whom the object's plugin says, or else the
 * record's own phone at once, otherwise the first related record with one,
 * looked up as the member. Anything the member may not read, or that fails
 * to load, is passed over.
 */
export function useCallTarget(client: ObjectsClient, object: ObjectDescription | undefined, record: ObjectRecord | undefined): CallTarget | null {
  const [related, setRelated] = useState<CallTarget | null>(null);
  const declared = useDeclaredCall(client, object, record);
  const finds = declared === undefined;
  const own = finds && object && record ? ownPhone(object, record) : null;
  const key = finds && object && record && !own ? relatedTargets(object, record).map(target => `${target.objectApiName}/${target.id}`).join(',') : '';

  useEffect(() => {
    setRelated(null);
    if (!object || !record || !key) return;
    const controller = new AbortController();
    const targets = relatedTargets(object, record);
    void (async () => {
      for (const target of targets) {
        try {
          const [description, found] = await Promise.all([
            client.describe(target.objectApiName, controller.signal),
            client.getRecord(target.objectApiName, target.id, controller.signal),
          ]);
          if (controller.signal.aborted) return;
          const phone = ownPhone(description, found);
          if (phone) { setRelated({href: phone.href, name: found.name || target.name, own: false}); return; }
        } catch {
          if (controller.signal.aborted) return;
          // Not readable, gone or offline: try the next one.
        }
      }
    })();
    return () => controller.abort();
    // The targets are fully described by the key.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, key]);

  if (declared !== undefined) return declared;
  if (own && record) return {href: own.href, name: record.name, own: true};
  return related;
}
