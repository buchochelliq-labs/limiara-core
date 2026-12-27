import {expect, it, vi} from 'vitest';
import {createFilesClient, FileProblem, photosOf, signatureOf, type FilePlace} from './client';

const one = '0197a5b0-0000-7000-8000-000000000001';
const two = '0197a5b0-0000-7000-8000-000000000002';
const place: FilePlace = {object: 'custom:job', record: 'rec/1', field: 'custom:photos'};
const base = '/api/v1/workspaces/ws%2F1/objects/custom%3Ajob/records/rec%2F1/files/custom%3Aphotos';
const answer = (body: unknown, status = 200) => new Response(status === 204 ? null : JSON.stringify(body), {status});
function client(...answers: Response[]) {
  const fetcher = vi.fn<typeof fetch>();
  for (const response of answers) fetcher.mockResolvedValueOnce(response);
  return {files: createFilesClient('ws/1', fetcher), fetcher};
}
const sent = (fetcher: ReturnType<typeof client>['fetcher'], call = 0) => {
  const [url, init] = fetcher.mock.calls[call] ?? [];
  return {url, method: init?.method ?? 'GET', body: typeof init?.body === 'string' ? JSON.parse(init.body) as unknown : undefined, credentials: init?.credentials};
};

it('shows a file by an address on the app\'s own origin, with nothing in it but the names', () => {
  const {files} = client();
  expect(files.address(place, one)).toBe(`${base}/${one}`);
  expect(files.address(place, one, {preview: true})).toBe(`${base}/${one}?size=preview`);
  expect(files.address(place, one, {preview: true, removed: true})).toBe(`${base}/removed/${one}?size=preview`);
});

it('takes from a value only what is a photo or a signature', () => {
  expect(photosOf([{id: one, caption: 'Before', added_at: '2026-12-24T11:42:00Z', sha256: 'x'}, {id: '../../etc'}, null, 'x', {id: two, caption: 7}])).toEqual([
    {id: one, caption: 'Before', addedAt: '2026-12-24T11:42:00Z'}, {id: two, caption: null, addedAt: null},
  ]);
  expect(photosOf('x')).toEqual([]);
  expect(signatureOf({id: one, signer: 'João Ferreira', signed_at: '2026-12-24T11:42:00Z'})).toEqual({id: one, signer: 'João Ferreira', signedAt: '2026-12-24T11:42:00Z'});
  expect(signatureOf(null)).toBeNull();
  expect(signatureOf({id: 'javascript:alert(1)'})).toBeNull();
});

it('sends a signature with the version that was on the screen, and the one it replaces', async () => {
  const {files, fetcher} = client(answer({id: one}, 201), answer({id: two}, 201));
  await files.sign(place, {image: 'iVBO', signer: 'João', replaces: null, shownVersion: 4});
  await files.sign(place, {image: 'iVBO', signer: 'João', replaces: one, shownVersion: 5});
  expect(sent(fetcher)).toEqual({url: base, method: 'POST', body: {image: 'iVBO', signer: 'João', shown_version: 4}, credentials: 'same-origin'});
  expect(sent(fetcher, 1).body).toEqual({image: 'iVBO', signer: 'João', replaces: one, shown_version: 5});
});

it('tells a refusal by its most telling code, and whether the app kept the image', async () => {
  const {files} = client(
    answer({code: 'storage.workspace_locked', kept: one}, 409),
    answer({code: 'validation.failed', errors: [{field: 'custom:photos', code: 'records.too_many_files', detail: ''}]}, 400),
    new Response('<html>', {status: 502}),
  );
  const refusal = async (what: Promise<unknown>) => what.then(() => null, (reason: unknown) => reason instanceof FileProblem ? [reason.code, reason.kept] : reason);
  const signed = {image: 'x', signer: 'x', replaces: null, shownVersion: 1};
  expect(await refusal(files.sign(place, signed))).toEqual(['storage.workspace_locked', true]);
  expect(await refusal(files.add(place, 'library'))).toEqual(['records.too_many_files', false]);
  expect(await refusal(files.add(place, 'library'))).toEqual(['', false]);
});

it('asks the shell for photos by place alone and counts what became of them', async () => {
  const {files, fetcher} = client(answer({cancelled: false, added: [one], kept: [two], not_added: [{code: 'photos.too_large', file: one}, {}]}));
  expect(await files.add(place, 'camera')).toEqual({cancelled: false, added: 1, kept: 1, problems: [{code: 'photos.too_large', file: one}, {code: '', file: null}]});
  expect(sent(fetcher)).toMatchObject({url: '/api/device/photos', method: 'POST', body: {...place, from: 'camera'}});
});

it('offers nothing where the shell offers nothing or does not answer', async () => {
  const {files} = client(answer({camera: true, library: false}), answer({}, 404));
  expect(await files.offered()).toEqual({camera: true, library: false});
  expect(await files.offered()).toEqual({camera: false, library: false});
});

it('reads what is on its way and what was refused, and says a refusal was seen', async () => {
  const waiting = {file: one, object: 'custom:job', record: 'r', field: 'f', kind: 'photo', at: '2026-12-24T11:42:00Z'};
  const {files, fetcher} = client(answer({waiting: [waiting, {file: 'x'}], refused: [{...waiting, file: two, kind: 'signature', code: 'validation.failed', errors: [{code: 'records.too_many_files'}]}]}), answer(null, 204));
  expect(await files.onTheirWay()).toEqual({waiting: [waiting], refused: [{...waiting, file: two, kind: 'signature', code: 'records.too_many_files'}]});
  await files.seen(two);
  expect(sent(fetcher, 1)).toMatchObject({url: `/api/device/files/refused/${two}`, method: 'DELETE'});
});

it('asks why an address shows no image', async () => {
  const {files} = client(answer({code: 'files.damaged'}, 404), answer({}), answer('x', 500));
  expect(await files.problem('/x')).toBe('files.damaged');
  expect(await files.problem('/x')).toBeNull();
  expect(await files.problem('/x')).toBe('failed');
});
