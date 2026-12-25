// A record's photos and signature (ADR 0055): the engine's file routes, and
// the shell's own for the camera and for images still on their way. The page
// never holds a photo's bytes: it shows an address, and asks the shell to
// take one. What the API answers is data, checked here and shown as text.

export const photosPath = '/api/device/photos';
export const filesPath = '/api/device/files';

/** The most characters of a caption and of a signer's name, as the engine counts them. */
export const FILE_TEXT_MAX = 255;

export type Photo = {id: string; caption: string | null; addedAt: string | null};
export type Signature = {id: string; signer: string; signedAt: string | null};
export type RemovedFile<T> = {file: T; removedAt: string | null; erasedFrom: string | null};
export type SignedChanges = {signature: string | null; fields: string[]; unrecorded: boolean};
/** Where a file is: an object, a record and a field, by API name and id. */
export type FilePlace = {object: string; record: string; field: string};
export type FileOnItsWay = FilePlace & {file: string; kind: 'photo' | 'signature'; at: string | null};
export type RefusedFile = FileOnItsWay & {code: string};
export type FilesOnTheirWay = {waiting: FileOnItsWay[]; refused: RefusedFile[]};
export type Offered = {camera: boolean; library: boolean};
/** What became of what was taken or chosen: `kept` is saved later, and `problems` has a code for each that is gone, and the id the app tells of it by. */
export type Added = {cancelled: boolean; added: number; kept: number; problems: {code: string; file: string | null}[]};

/** A refusal, by its stable code; `kept` when the app holds the image and saves it itself. */
export class FileProblem extends Error {
  constructor(readonly code: string, readonly kept = false) {
    super(code);
  }
}

type Data = Record<string, unknown>;
const data = (value: unknown): Data => value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Data : {};
const list = (value: unknown): unknown[] => Array.isArray(value) ? value : [];
const text = (value: unknown): string | null => typeof value === 'string' ? value : null;
/** An id goes into an address: nothing but an id. */
const id = (value: unknown): string | null => typeof value === 'string' && /^[0-9a-f-]{36}$/i.test(value) ? value : null;

function photo(value: unknown): Photo | null {
  const from = data(value);
  const known = id(from.id);
  return known === null ? null : {id: known, caption: text(from.caption), addedAt: text(from.added_at)};
}

function signature(value: unknown): Signature | null {
  const from = data(value);
  const known = id(from.id);
  return known === null ? null : {id: known, signer: text(from.signer) ?? '', signedAt: text(from.signed_at)};
}

const present = <T>(value: T | null): value is T => value !== null;

/** The photos a record's field holds, in order. */
export const photosOf = (value: unknown): Photo[] => list(value).map(photo).filter(present);
/** The signature a record's field holds. */
export const signatureOf = (value: unknown): Signature | null => signature(value);

function onItsWay(value: unknown): FileOnItsWay | null {
  const from = data(value);
  const file = id(from.file);
  const [object, record, field] = [text(from.object), text(from.record), text(from.field)];
  if (!file || !object || !record || !field) return null;
  return {file, object, record, field, kind: from.kind === 'signature' ? 'signature' : 'photo', at: text(from.at)};
}

/** The most telling code of a problem body: the engine's own for a value, else the problem's. */
function problemOf(body: unknown): FileProblem {
  const from = data(body);
  const first = text(data(list(from.errors)[0]).code);
  return new FileProblem(first ?? text(from.code) ?? '', typeof from.kept === 'string');
}

export type FilesClient = {
  /** The address of a file, or of a photo's small one; the app's own origin only. */
  address(place: FilePlace, file: string, options?: {preview?: boolean; removed?: boolean}): string;
  /** Why an address showed no image: a code, or null when it does now. */
  problem(address: string): Promise<string | null>;
  changes(place: FilePlace, signal?: AbortSignal): Promise<SignedChanges>;
  removedPhotos(place: FilePlace, signal?: AbortSignal): Promise<RemovedFile<Photo>[]>;
  removedSignatures(place: FilePlace, signal?: AbortSignal): Promise<RemovedFile<Signature>[]>;
  putBack(place: FilePlace, file: string): Promise<void>;
  erase(place: FilePlace, file: string): Promise<void>;
  /** `image` is a PNG in base64; `shownVersion` is the version of the record that was on the screen. */
  sign(place: FilePlace, signed: {image: string; signer: string; replaces: string | null; shownVersion: number}): Promise<void>;
  /** What the device takes photos with; asks the member nothing. */
  offered(signal?: AbortSignal): Promise<Offered>;
  /** Opens the camera or the photo picker, and answers once the member is done with it. */
  add(place: FilePlace, from: 'camera' | 'library'): Promise<Added>;
  onTheirWay(signal?: AbortSignal): Promise<FilesOnTheirWay>;
  /** The member saw that this image was refused. */
  seen(file: string): Promise<void>;
};

export function createFilesClient(workspaceId: string, fetcher: typeof fetch = (...args) => fetch(...args)): FilesClient {
  const part = encodeURIComponent;
  const base = ({object, record, field}: FilePlace) => `/api/v1/workspaces/${part(workspaceId)}/objects/${part(object)}/records/${part(record)}/files/${part(field)}`;
  async function request(url: string, init: RequestInit & {json?: unknown} = {}): Promise<unknown> {
    const {json, ...rest} = init;
    let response: Response;
    try {
      response = await fetcher(url, {...rest, credentials: 'same-origin', headers: {accept: 'application/json', ...(json === undefined ? {} : {'content-type': 'application/json'})}, body: json === undefined ? undefined : JSON.stringify(json)});
    } catch (error) {
      if (rest.signal?.aborted) throw error;
      throw new FileProblem('');
    }
    const body: unknown = await response.json().catch(() => ({}));
    if (!response.ok) throw problemOf(body);
    return body;
  }
  const removed = async <T>(place: FilePlace, read: (value: unknown) => T | null, signal?: AbortSignal): Promise<RemovedFile<T>[]> =>
    list(data(await request(`${base(place)}/removed`, {signal})).data).flatMap(entry => {
      const from = data(entry);
      const file = read(from.file);
      return file ? [{file, removedAt: text(from.removed_at), erasedFrom: text(from.erased_from)}] : [];
    });
  return {
    address: (place, file, {preview = false, removed: gone = false} = {}) => `${base(place)}/${gone ? 'removed/' : ''}${part(file)}${preview ? '?size=preview' : ''}`,
    async problem(address) {
      try {
        const response = await fetcher(address, {credentials: 'same-origin'});
        if (response.ok) { await response.body?.cancel().catch(() => undefined); return null; }
        return problemOf(await response.json().catch(() => ({}))).code || 'failed';
      } catch {
        return 'failed';
      }
    },
    async changes(place, signal) {
      const from = data(await request(`${base(place)}/changes`, {signal}));
      return {signature: id(from.signature), fields: list(from.fields).flatMap(field => text(field) ?? []), unrecorded: from.unrecorded === true};
    },
    removedPhotos: (place, signal) => removed(place, photo, signal),
    removedSignatures: (place, signal) => removed(place, signature, signal),
    async putBack(place, file) { await request(`${base(place)}/removed/${part(file)}/restore`, {method: 'POST'}); },
    async erase(place, file) { await request(`${base(place)}/removed/${part(file)}`, {method: 'DELETE'}); },
    async sign(place, {image, signer, replaces, shownVersion}) {
      await request(base(place), {method: 'POST', json: {image, signer, ...(replaces ? {replaces} : {}), shown_version: shownVersion}});
    },
    async offered(signal) {
      try {
        const from = data(await request(photosPath, {signal}));
        return {camera: from.camera === true, library: from.library === true};
      } catch {
        return {camera: false, library: false};
      }
    },
    async add(place, from) {
      const answer = data(await request(photosPath, {method: 'POST', json: {...place, from}}));
      return {cancelled: answer.cancelled === true, added: list(answer.added).length, kept: list(answer.kept).length, problems: list(answer.not_added).map(one => ({code: text(data(one).code) ?? '', file: id(data(one).file)}))};
    },
    async onTheirWay(signal) {
      const from = data(await request(filesPath, {signal}));
      return {
        waiting: list(from.waiting).map(onItsWay).filter(present),
        refused: list(from.refused).flatMap(entry => {
          const file = onItsWay(entry);
          return file ? [{...file, code: problemOf(entry).code}] : [];
        }),
      };
    },
    async seen(file) { await request(`${filesPath}/refused/${part(file)}`, {method: 'DELETE'}); },
  };
}
