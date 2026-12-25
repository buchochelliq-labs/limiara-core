import {ObjectsApiError, type ObjectRecord, type ObjectsClient} from '../api';
import {FileProblem, photosOf, signatureOf} from './client';

/**
 * Saves a change to a field that holds files as an ordinary change to the
 * record. When someone else changed the record first, the change is made
 * once more to what it holds now, so nobody's photo or caption is lost.
 */
async function change(client: ObjectsClient, object: string, record: ObjectRecord, field: string, next: (held: unknown) => unknown): Promise<ObjectRecord> {
  const save = ({id, version, values}: ObjectRecord) => client.updateRecord(object, id, version, {[field]: next(values[field])});
  try {
    return await save(record);
  } catch (reason) {
    if (!(reason instanceof ObjectsApiError) || reason.code !== 'records.version_conflict') throw reason;
    return save(await client.getRecord(object, record.id));
  }
}

/** Writes one photo's caption; null clears it. The others are sent by id alone, which leaves theirs as they are. */
export const saveCaption = (client: ObjectsClient, object: string, record: ObjectRecord, field: string, photo: string, caption: string | null) =>
  change(client, object, record, field, held => {
    const photos = photosOf(held);
    if (!photos.some(one => one.id === photo)) throw new FileProblem('resource.unavailable');
    return photos.map(({id}) => id === photo ? {id, caption} : {id});
  });

/** Takes one photo off the record; it can be put back for a time. */
export const removePhoto = (client: ObjectsClient, object: string, record: ObjectRecord, field: string, photo: string) =>
  change(client, object, record, field, held => photosOf(held).filter(({id}) => id !== photo).map(({id}) => ({id})));

/** Takes the signature off the record, and only the one the member was asked about. */
export const removeSignature = (client: ObjectsClient, object: string, record: ObjectRecord, field: string, signature: string) =>
  change(client, object, record, field, held => {
    if (signatureOf(held)?.id !== signature) throw new FileProblem('records.signature_changed');
    return null;
  });
