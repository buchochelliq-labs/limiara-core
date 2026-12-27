// @vitest-environment happy-dom
import {act, StrictMode} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../../i18n/LanguageProvider';
import {FilesLocked} from '../../shell/FilesLocked';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectRecord, type ObjectsClient} from '../api';
import {ObjectRecordPage} from '../ObjectPages';
import {FileProblem, type FilesClient, type FilesOnTheirWay} from './client';
import {FilesContext} from './context';
import {IMAGE_AGAIN_MS} from './FileImage';
// Loaded here, so that no test waits for the page's lazy import of it.
import './RecordFiles';
import RefusedImages from './RefusedImages';
import {filesChanged, WAITING_LOOK_MS} from './useOnTheirWay';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const id = (n: number) => `0197a5b0-0000-7000-8000-00000000000${n}`;
const photo = (n: number, caption?: string) => ({id: id(n), sha256: 'x', added_at: '2026-12-24T11:42:00Z', ...(caption ? {caption} : {})});
const signed = {id: id(9), signer: 'João Ferreira', signed_at: '2026-12-24T11:42:00Z', signed_version: 3, version: 4};
const field = (apiName: string, label: string, type: string, access = {read: true, edit: true}) => ({apiName, label, description: null, type, origin: 'workspace', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, access});

let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  clock = 0;
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: true, media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as unknown as MediaQueryList);
  vi.spyOn(HTMLCanvasElement.prototype, 'toDataURL').mockReturnValue('data:image/png;base64,iVBO');
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.restoreAllMocks(); vi.useRealTimers(); });

/** A record with photos and a signature, kept by an engine that behaves as the API says. */
function world(values: Record<string, unknown> = {}, {canEditFiles = true, rights = {edit: true, delete: true, share: false}} = {}) {
  const fixture = createFixtureObjectsClient();
  const state = {
    record: {id: 'r1', name: 'Leak under the sink', owner: null, createdAt: '', createdBy: null, updatedAt: '', updatedBy: null, version: 3, isDeleted: false, archivedAt: null, notes: null, values: {'custom:day': '2026-12-24', ...values}, related: {}, relatedObjects: {}, rights} as unknown as ObjectRecord,
    way: {waiting: [], refused: []} as FilesOnTheirWay,
    removed: [] as {file: ReturnType<typeof photo>; removedAt: string; erasedFrom: string}[],
  };
  const put = (next: Record<string, unknown>) => { state.record = {...state.record, version: state.record.version + 1, values: {...state.record.values, ...next}}; };
  const access = {read: true, edit: canEditFiles};
  const client = {
    ...fixture,
    describe: vi.fn(async () => ({...await fixture.describe('custom:project'), apiName: 'custom:visit', label: 'Visit', pathField: null, calendarStart: 'custom:day', trackHistory: false, access: {create: true, read: true, edit: true, delete: true}, fields: [field('custom:day', 'Day', 'date'), field('custom:notes', 'Completion notes', 'long_text'), field('custom:photos', 'Photos', 'photos', access), field('custom:signature', 'Customer’s signature', 'signature', access)]})),
    getRecord: vi.fn(async () => state.record),
    updateRecord: vi.fn(async (_: string, __: string, version: number, next: Record<string, unknown>) => {
      if (version !== state.record.version) throw new ObjectsApiError('conflict', 'records.version_conflict');
      const held = state.record.values['custom:photos'] as ReturnType<typeof photo>[] | undefined ?? [];
      if (Array.isArray(next['custom:photos'])) next = {'custom:photos': (next['custom:photos'] as {id: string; caption?: string | null}[]).map(one => ({...held.find(item => item.id === one.id), ...one}))};
      put(next);
      return state.record;
    }),
  } as unknown as ObjectsClient & {updateRecord: ReturnType<typeof vi.fn>; getRecord: ReturnType<typeof vi.fn>};
  const files = {
    address: vi.fn<FilesClient['address']>((place, file, {preview = false, removed = false} = {}) => `/f/${place.field}/${removed ? 'removed/' : ''}${file}${preview ? '?size=preview' : ''}`),
    problem: vi.fn<FilesClient['problem']>(async () => 'files.damaged'),
    changes: vi.fn<FilesClient['changes']>(async () => ({signature: id(9), fields: [], unrecorded: false})),
    removedPhotos: vi.fn<FilesClient['removedPhotos']>(async () => state.removed.map(({file, ...rest}) => ({file: {id: file.id, caption: null, addedAt: null}, ...rest}))),
    removedSignatures: vi.fn<FilesClient['removedSignatures']>(async () => []),
    putBack: vi.fn<FilesClient['putBack']>(async () => { state.removed = []; put({'custom:photos': [photo(1)]}); }),
    erase: vi.fn<FilesClient['erase']>(async () => { state.removed = []; }),
    sign: vi.fn<FilesClient['sign']>(async () => { put({'custom:signature': signed}); }),
    offered: vi.fn<FilesClient['offered']>(async () => ({camera: true, library: true})),
    add: vi.fn<FilesClient['add']>(async () => { put({'custom:photos': [photo(1)]}); return {cancelled: false, added: 1, kept: 0, problems: []}; }),
    onTheirWay: vi.fn<FilesClient['onTheirWay']>(async () => state.way),
    seen: vi.fn<FilesClient['seen']>(async file => { state.way = {...state.way, refused: state.way.refused.filter(one => one.file !== file)}; }),
  };
  return {client, files, state, put};
}
type World = ReturnType<typeof world>;
const settle = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const page = ({client, files}: World, {locked = false, language = 'en-GB', held = true}: {locked?: boolean; language?: string; held?: boolean} = {}) => <LanguageProvider preferred={[language]}><FilesLocked locked={locked}><FilesContext.Provider value={held ? files : null}><ObjectRecordPage client={client} apiName="custom:visit" recordId="r1" onNavigate={() => undefined} /></FilesContext.Provider></FilesLocked></LanguageProvider>;
async function show(shown: World, options: Parameters<typeof page>[1] = {}) { await act(async () => { root.render(page(shown, options)); }); await settle(); await settle(); }

const all = <T extends Element>(selector: string) => [...document.querySelectorAll<T>(selector)];
/** What a member reads, without the marks that keep a name's direction to itself. */
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2066-\u2069]/g, '');
const named = (name: string) => all<HTMLButtonElement>('button').find(button => plain(button.getAttribute('aria-label') ?? button.textContent) === name);
const button = (name: string) => { const found = named(name); if (!found) throw new Error(`no button "${name}" among ${all('button').map(one => plain(one.getAttribute('aria-label') ?? one.textContent)).join(' | ')}`); return found; };
const press = async (name: string) => { await act(async () => { button(name).click(); }); await settle(); };
const type = async (value: string) => { const input = document.querySelector<HTMLInputElement>('.file-screen input'); if (!input) throw new Error('no field'); await act(async () => { Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(input, value); input.dispatchEvent(new Event('input', {bubbles: true})); }); };
const text = () => plain(document.body.textContent);
const answerYes = async (name: string) => { clock += 1000; await press(name); };

describe('photos on a record', () => {
  it('starts empty, offers the camera and the library, and shows what was taken', async () => {
    const shown = world();
    await show(shown);
    expect(text()).toContain('No photos yet');
    await press('Take photo');
    expect(shown.files.add).toHaveBeenCalledWith({object: 'custom:visit', record: 'r1', field: 'custom:photos'}, 'camera');
    expect(named('Photo 1 of 1')).toBeDefined();
    expect(text()).toContain('1 photo added.');
    expect(document.querySelector('.photo-tile img')?.getAttribute('src')).toBe(`/f/custom:photos/${id(1)}?size=preview`);
  });

  it('is not shown where no files are kept, nor as text among the details', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown, {held: false});
    expect(document.querySelector('.file-section')).toBeNull();
    expect([...all('.object-fields dt')].map(term => term.textContent)).not.toContain('Photos');
    expect(text()).not.toContain('[object Object]');
  });

  it('lets a member who may not change the field look, and no more', async () => {
    const shown = world({'custom:photos': [photo(1, 'Before')], 'custom:signature': signed}, {canEditFiles: false});
    await show(shown);
    expect(shown.files.offered).not.toHaveBeenCalled();
    expect(shown.files.removedPhotos).not.toHaveBeenCalled();
    for (const name of ['Take photo', 'Choose photos', 'Replace the signature of João Ferreira']) expect(named(name)).toBeUndefined();
    await press('Photo 1 of 1, Before');
    expect(document.querySelector('.file-screen input')).toBeNull();
    expect(named('Remove photo 1 of 1')).toBeUndefined();
  });

  it('says why the camera is refused and still offers the library', async () => {
    const shown = world();
    shown.files.add.mockRejectedValueOnce(new FileProblem('photos.denied'));
    await show(shown);
    await press('Take photo');
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('may not use the camera');
    expect(named('Choose photos')).toBeDefined();
  });

  it('says how many of those chosen were not added and why, once for each reason', async () => {
    const shown = world();
    shown.files.add.mockResolvedValueOnce({cancelled: false, added: 0, kept: 0, problems: [{code: 'photos.not_fetched', file: id(21)}, {code: 'photos.not_fetched', file: id(22)}, {code: 'photos.too_large', file: id(23)}]});
    await show(shown);
    await press('Choose photos');
    const alert = plain(document.querySelector('[role="alert"]')?.textContent);
    expect(alert).toContain('3 photos were not added.');
    expect(alert.match(/could not be fetched/g)).toHaveLength(1);
    expect(alert).toContain('too large');
  });

  it('says a photo is still being saved, and reads the record again once it is', async () => {
    const shown = world();
    await show(shown);
    vi.useFakeTimers();
    const flush = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
    shown.files.add.mockImplementationOnce(async () => {
      shown.state.way = {waiting: [{file: id(1), object: 'custom:visit', record: 'r1', field: 'custom:photos', kind: 'photo', at: null}], refused: []};
      return {cancelled: false, added: 0, kept: 1, problems: []};
    });
    await act(async () => { button('Take photo').click(); });
    await flush(10);
    expect(text()).toContain('1 photo is still being saved. Keep the app open until it is saved.');
    shown.state.way = {waiting: [], refused: []};
    shown.put({'custom:photos': [photo(1)]});
    await flush(WAITING_LOOK_MS + 10);
    expect(text()).not.toContain('still being saved');
    expect(named('Photo 1 of 1')).toBeDefined();
  });

  it('opens one photo, goes to the next and saves the caption on the way', async () => {
    const shown = world({'custom:photos': [photo(1, 'Before'), photo(2)]});
    await show(shown);
    await press('Photo 1 of 2, Before');
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('1 of 2');
    await type('Before: leaking elbow joint ');
    await press('Next photo');
    expect(shown.client.updateRecord).toHaveBeenCalledWith('custom:visit', 'r1', 3, {'custom:photos': [{id: id(1), caption: 'Before: leaking elbow joint'}, {id: id(2)}]});
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('2 of 2');
    await press('Next photo');
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('2 of 2');
    await press('Done');
    expect(document.querySelector('.file-screen')).toBeNull();
    expect(shown.client.updateRecord).toHaveBeenCalledTimes(1);
    expect(named('Photo 1 of 2, Before: leaking elbow joint')).toBeDefined();
  });

  it('goes to the next photo with a swipe and not with a scroll', async () => {
    await show(world({'custom:photos': [photo(1), photo(2)]}));
    await press('Photo 1 of 2');
    const swipe = async (from: [number, number], to: [number, number]) => {
      const stage = document.querySelector('.photo-viewer__stage');
      const send = (name: string, [clientX, clientY]: [number, number]) => { const event = new Event(name, {bubbles: true}); Object.assign(event, {touches: name === 'touchstart' ? [{clientX, clientY}] : [], changedTouches: [{clientX, clientY}]}); stage?.dispatchEvent(event); };
      await act(async () => { send('touchstart', from); send('touchend', to); });
      await settle();
    };
    const position = () => plain(document.querySelector('.file-screen__position')?.textContent);
    await swipe([200, 200], [140, 40]);
    expect(position()).toBe('1 of 2');
    await swipe([200, 200], [100, 210]);
    expect(position()).toBe('2 of 2');
    await swipe([100, 200], [200, 200]);
    expect(position()).toBe('1 of 2');
  });

  it('saves a caption on a record someone else changed, without undoing their change', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    await press('Photo 1 of 1');
    shown.put({'custom:photos': [photo(1), photo(2, 'Theirs')]});
    await type('Mine');
    await press('Done');
    expect(shown.client.updateRecord).toHaveBeenLastCalledWith('custom:visit', 'r1', 4, {'custom:photos': [{id: id(1), caption: 'Mine'}, {id: id(2)}]});
    expect(named('Photo 2 of 2, Theirs')).toBeDefined();
  });

  it('says that a photo has gone when its caption cannot be saved for that', async () => {
    const shown = world({'custom:photos': [photo(1), photo(2)]});
    await show(shown);
    await press('Photo 1 of 2');
    await type('Too late');
    shown.put({'custom:photos': [photo(2)]});
    await press('Done');
    expect(document.querySelector('.file-screen [role="alert"]')).not.toBeNull();
    // Only the try on what was on the screen, and none that changes nothing.
    expect(shown.client.updateRecord).toHaveBeenCalledTimes(1);
  });

  it('keeps a caption that was refused on the screen, and lets the member leave without it', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    await press('Photo 1 of 1');
    await type('Bad');
    shown.client.updateRecord.mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:photos', code: 'records.file_text_invalid', detail: ''}]));
    await press('Done');
    expect(document.querySelector('.file-screen [role="alert"]')?.textContent).toContain('The caption was not saved.');
    expect(document.querySelector<HTMLInputElement>('.file-screen input')?.value).toBe('Bad');
    await press('Leave without saving it');
    expect(document.querySelector('.file-screen')).toBeNull();
  });

  it('removes one photo without asking, since it can be put back', async () => {
    const shown = world({'custom:photos': [photo(1), photo(2)]});
    await show(shown);
    await press('Photo 2 of 2');
    clock += 1000;
    await press('Remove photo 2 of 2');
    expect(shown.client.updateRecord).toHaveBeenCalledWith('custom:visit', 'r1', 3, {'custom:photos': [{id: id(1)}]});
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('1 of 1');
    clock += 1000;
    await press('Remove photo 1 of 1');
    expect(document.querySelector('.file-screen')).toBeNull();
    expect(text()).toContain('You can put it back.');
  });

  it('puts a removed photo back, and asks before deleting one for good', async () => {
    const shown = world();
    shown.state.removed = [{file: photo(1), removedAt: '2026-12-24T10:00:00Z', erasedFrom: '2027-01-08T10:00:00Z'}];
    await show(shown);
    expect(document.querySelector('.removed-photos li')).toBeNull();
    await press('1 removed photo');
    expect(text()).toContain('Removed 24 December 2026');
    expect(text()).toContain('Erased from 8 January 2027');
    clock += 1000;
    await press('Delete removed photo 1 now, removed 24 December 2026');
    expect(shown.files.erase).not.toHaveBeenCalled();
    await answerYes('Cancel');
    await press('Put back removed photo 1, removed 24 December 2026');
    expect(shown.files.putBack).toHaveBeenCalledOnce();
    expect(named('Photo 1 of 1')).toBeDefined();
    expect(named('1 removed photo')).toBeUndefined();
  });

  it('shows a damaged photo as damaged, with its caption, and the rest of the record', async () => {
    const shown = world({'custom:photos': [photo(1, 'Before'), photo(2)]});
    await show(shown);
    await act(async () => { document.querySelector('.photo-tile img')?.dispatchEvent(new Event('error')); });
    await settle();
    expect(document.querySelector('.photo-tile .file-damaged')?.textContent).toContain('This photo is missing or damaged');
    expect(document.querySelector('.photo-tile .file-damaged')?.textContent).toContain('Before');
    expect(named('Photo 1 of 2, Before. It is missing or damaged.')).toBeDefined();
    expect(all('.photo-tile img')).toHaveLength(1);
  });

  it('asks for an image again when the phone was locked for a moment', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    vi.useFakeTimers();
    shown.files.problem.mockResolvedValue('storage.workspace_locked');
    const first = document.querySelector('.photo-tile img');
    await act(async () => { first?.dispatchEvent(new Event('error')); await vi.advanceTimersByTimeAsync(IMAGE_AGAIN_MS + 1); });
    expect(document.querySelector('.photo-tile img')).not.toBe(first);
    expect(document.querySelector('.file-damaged')).toBeNull();
  });

  it('drops every image while the phone is locked and asks again after', async () => {
    const shown = world({'custom:photos': [photo(1)], 'custom:signature': signed});
    await show(shown);
    expect(all('img.file-image')).toHaveLength(2);
    await show(shown, {locked: true});
    expect(all('img.file-image')).toHaveLength(0);
    await show(shown);
    expect(all('img.file-image')).toHaveLength(2);
  });

  it('shows a caption as text, whatever it holds', async () => {
    await show(world({'custom:photos': [photo(1, '<img src=x onerror=alert(1)>')]}));
    expect(all('img')).toHaveLength(1);
  });
});

describe('a signature on a record', () => {
  const draw = async () => {
    const canvas = document.querySelector('canvas');
    const send = (name: string, clientX: number) => canvas?.dispatchEvent(new PointerEvent(name, {bubbles: true, pointerId: 1, clientX, clientY: 20}));
    await act(async () => { send('pointerdown', 10); send('pointermove', 60); send('pointerup', 60); });
  };
  const area = () => document.querySelector('canvas')?.getAttribute('aria-label');

  it('waits for a mark and a name, and sends the version that was on the screen', async () => {
    const shown = world();
    await show(shown);
    expect(text()).toContain('Customer’s signature, missing');
    await press('Get signature');
    const screen = plain(document.querySelector('.file-screen')?.textContent);
    expect(screen).toContain('Leak under the sink · 24 December');
    expect(area()).toBe('Signature area, empty');
    expect(button('Save signature').disabled).toBe(true);
    await type(' João Ferreira ');
    expect(button('Save signature').disabled).toBe(true);
    await draw();
    expect(area()).toBe('Signature area, signed');
    // Someone changes the record meanwhile: the person signed what the screen said.
    shown.put({'custom:notes': 'Other work'});
    await press('Save signature');
    expect(shown.files.sign).toHaveBeenCalledWith({object: 'custom:visit', record: 'r1', field: 'custom:signature'}, {image: 'iVBO', signer: 'João Ferreira', replaces: null, shownVersion: 3});
    expect(document.querySelector('.file-screen')).toBeNull();
    expect(document.querySelector('.signature-card img')?.getAttribute('alt')).toMatch(/^Signature of João Ferreira, signed 24 December 2026, \d\d:\d\d$/);
  });

  it('starts again with Clear', async () => {
    await show(world());
    await press('Get signature');
    await draw();
    await type('João');
    await press('Clear');
    expect(area()).toBe('Signature area, empty');
    expect(button('Save signature').disabled).toBe(true);
  });

  it('keeps the screen and the strokes when a signature is refused', async () => {
    const shown = world();
    shown.files.sign.mockRejectedValueOnce(new FileProblem('records.shown_version_invalid'));
    await show(shown);
    await press('Get signature');
    await draw();
    await type('João');
    await press('Save signature');
    expect(document.querySelector('.file-screen [role="alert"]')?.textContent).toContain('The record changed in the meantime');
    expect(area()).toBe('Signature area, signed');
  });

  it('reads the record again when what was signed is not what the app holds, so that the next one is taken', async () => {
    const shown = world();
    shown.files.sign.mockRejectedValueOnce(new FileProblem('records.shown_version_invalid'));
    await show(shown);
    await press('Get signature');
    await draw();
    await type('João');
    shown.state.record = {...shown.state.record, version: 2};
    await press('Save signature');
    await press('Visit');
    await answerYes('Leave without saving');
    await press('Get signature');
    await draw();
    await type('João');
    await press('Save signature');
    expect(shown.files.sign.mock.calls[1]?.[1]).toMatchObject({shownVersion: 2});
  });

  /** The app as it takes a signature: only over the one it has. */
  const strictly = (shown: World) => shown.files.sign.mockImplementation(async (_, {replaces, signer}) => {
    const held = shown.state.record.values['custom:signature'] as {id: string} | null | undefined;
    if ((held?.id ?? null) !== replaces) throw new FileProblem('records.signature_changed');
    shown.put({'custom:signature': {...signed, id: id(8), signer}});
  });
  const refusal = () => plain(document.querySelector('.file-screen [role="alert"]')?.textContent);

  it('asks before it replaces a signature that came meanwhile, and saves on yes', async () => {
    const shown = world();
    strictly(shown);
    await show(shown);
    await press('Get signature');
    await draw();
    await type('Maria');
    shown.put({'custom:signature': signed});
    await press('Save signature');
    expect(text()).toContain('Replace this signature?');
    expect(text()).toContain('The signature of João Ferreira stays until the new one is saved.');
    expect(refusal()).toBe('');
    await answerYes('Cancel');
    expect(area()).toBe('Signature area, signed');
    expect(refusal()).toContain('The signature that is there was kept.');
    expect(shown.state.record.values['custom:signature']).toMatchObject({id: id(9)});
    // Asked again at the next try, since the answer was no.
    await press('Save signature');
    await answerYes('Replace the signature');
    // Still what the person who signed had seen, and no press more.
    expect(shown.files.sign.mock.calls.map(call => call[1].replaces)).toEqual([null, null, id(9)]);
    expect(shown.files.sign.mock.calls[2]?.[1]).toMatchObject({signer: 'Maria', shownVersion: 3});
    expect(document.querySelector('.file-screen')).toBeNull();
    expect(text()).toContain('Signature saved.');
  });

  it('asks again when yet another signature came while it asked', async () => {
    const shown = world();
    strictly(shown);
    await show(shown);
    await press('Get signature');
    await draw();
    await type('Maria');
    shown.put({'custom:signature': signed});
    await press('Save signature');
    shown.put({'custom:signature': {...signed, id: id(7), signer: 'Rui'}});
    await answerYes('Replace the signature');
    expect(text()).toContain('The signature of Rui stays until the new one is saved.');
    expect(shown.state.record.values['custom:signature']).toMatchObject({id: id(7)});
    await answerYes('Replace the signature');
    // Each time the one the member was asked about, and never one they were not.
    expect(shown.files.sign.mock.calls.map(call => call[1].replaces)).toEqual([null, id(9), id(7)]);
    expect(document.querySelector('.file-screen')).toBeNull();
  });

  it('says to press Save again when the signature to replace has gone, or the record cannot be read', async () => {
    const shown = world({'custom:signature': signed});
    strictly(shown);
    await show(shown);
    await press('Replace the signature of João Ferreira');
    await answerYes('Get a new signature');
    await draw();
    await type('Maria');
    shown.put({'custom:signature': null});
    shown.client.getRecord.mockRejectedValueOnce(new Error('no answer'));
    await press('Save signature');
    expect(refusal()).toContain('Tap “Save signature” again.');
    await press('Save signature');
    expect(area()).toBe('Signature area, signed');
    expect(refusal()).toContain('is no longer there');
    expect(refusal()).toContain('Tap “Save signature” again.');
    expect(refusal()).not.toContain('Look at it');
    await press('Save signature');
    expect(shown.files.sign.mock.calls.map(call => call[1].replaces)).toEqual([id(9), id(9), null]);
    expect(document.querySelector('.file-screen')).toBeNull();
  });

  it('does not ask for the signature again when the app keeps it to save later', async () => {
    const shown = world();
    shown.files.sign.mockImplementationOnce(async () => {
      shown.state.way = {waiting: [{file: id(9), object: 'custom:visit', record: 'r1', field: 'custom:signature', kind: 'signature', at: null}], refused: []};
      throw new FileProblem('storage.workspace_locked', true);
    });
    await show(shown);
    await press('Get signature');
    await draw();
    await type('João');
    await press('Save signature');
    expect(document.querySelector('.file-screen')).toBeNull();
    expect(text()).toContain('The signature is still being saved. Keep the app open until it is saved.');
    expect(named('Get signature')).toBeUndefined();
  });

  it('asks before replacing or removing the one that is there', async () => {
    const shown = world({'custom:signature': signed});
    await show(shown);
    await press('Replace the signature of João Ferreira');
    expect(document.querySelector('canvas')).toBeNull();
    await answerYes('Get a new signature');
    await draw();
    await type('Maria');
    await press('Save signature');
    expect(shown.files.sign.mock.calls[0]?.[1]).toMatchObject({replaces: id(9), signer: 'Maria'});
    await press('Remove the signature of João Ferreira');
    expect(shown.client.updateRecord).not.toHaveBeenCalled();
    await answerYes('Remove signature');
    expect(shown.client.updateRecord).toHaveBeenCalledWith('custom:visit', 'r1', 4, {'custom:signature': null});
  });

  it('never removes another signature than the one asked about', async () => {
    const shown = world({'custom:signature': signed});
    await show(shown);
    await press('Remove the signature of João Ferreira');
    shown.put({'custom:signature': {...signed, id: id(8), signer: 'Maria'}});
    await answerYes('Remove signature');
    expect(shown.state.record.values['custom:signature']).toMatchObject({id: id(8)});
    expect(text()).toContain('The signature changed in the meantime.');
  });

  it('says what changed after it was signed, by the names the member knows', async () => {
    const shown = world({'custom:signature': signed});
    shown.files.changes.mockResolvedValue({signature: id(9), fields: ['custom:notes', 'name'], unrecorded: true});
    await show(shown);
    expect(text()).toContain('Changed after signing: Completion notes and Project name');
    expect(text()).toContain('No history was kept of what.');
  });

  it('is Portuguese for a member who reads Portuguese', async () => {
    await show(world({'custom:photos': [photo(1)], 'custom:signature': signed}), {language: 'pt-PT'});
    await vi.waitFor(async () => { await settle(); expect(text()).toContain('Tirar fotografia'); }, {timeout: 5000});
    expect(document.querySelector('.signature-card img')?.getAttribute('alt')).toContain('Assinatura de João Ferreira, assinada a 24 de dezembro de 2026');
  });
});

it('says how images that wait in another workspace are saved', async () => {
  const shown = world();
  shown.files.add.mockRejectedValue(new FileProblem('files.too_many_waiting'));
  await show(shown);
  await press('Take photo');
  expect(text()).toContain('Those of another workspace are saved when you open it.');
  await show(shown, {language: 'pt-PT'});
  await vi.waitFor(async () => { await settle(); expect(text()).toContain('As de outro espaço de trabalho são guardadas quando o abrir.'); }, {timeout: 5000});
});

describe('an image refused in the background', () => {
  it('is told of on any page until the member hides it', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [{file: id(1), object: 'custom:visit', record: 'r1', field: 'custom:photos', kind: 'photo', at: '2026-12-24T11:42:00Z', code: 'records.too_many_files'}]};
    const go = vi.fn();
    await act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><FilesContext.Provider value={shown.files}><RefusedImages routeOf={(object, record) => `/o/${object}/${record}`} nameOf={async () => null} onNavigate={go} /></FilesContext.Provider></LanguageProvider>); });
    await settle();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('A photo could not be saved');
    expect(text()).toContain('No more photos fit here.');
    await act(async () => { document.querySelector<HTMLAnchorElement>('.refused-images a')?.click(); });
    expect(go).toHaveBeenCalledWith('/o/custom:visit/r1');
    clock += 1000;
    await press('Hide this notice');
    expect(shown.files.seen).toHaveBeenCalledWith(id(1));
    expect(document.querySelector('[role="alert"]')).toBeNull();
  });
});

/** The browser's history: one page before this one, and what is opened over it. */
function historyOf() {
  const entries: unknown[] = [null, null];
  let at = 1;
  Object.defineProperty(window.history, 'state', {configurable: true, get: () => entries[at]});
  vi.spyOn(window.history, 'pushState').mockImplementation(state => { entries.splice(at + 1); entries.push(state); at += 1; });
  vi.spyOn(window.history, 'replaceState').mockImplementation(state => { entries[at] = state; });
  vi.spyOn(window.history, 'back').mockImplementation(() => { setTimeout(() => { at -= 1; window.dispatchEvent(new PopStateEvent('popstate')); }); });
  return {
    /** How many entries lie over the record's own: none once everything is closed. */
    over: () => at - 1,
    back: async () => { await act(async () => { window.history.back(); }); await settle(); await settle(); },
  };
}
afterEach(() => { Reflect.deleteProperty(window.history, 'state'); });
/** A promise to be settled by the test. */
function later<T>() {
  let give: (value: T) => void = () => undefined;
  const promise = new Promise<T>(resolve => { give = resolve; });
  return {promise, give: async (value: T) => { await act(async () => { give(value); }); await settle(); }};
}
const screen = () => document.querySelector<HTMLDialogElement>('.file-screen');
const twice = async (name: string) => { await act(async () => { const one = button(name); one.click(); one.click(); }); await settle(); };
const refusedPhoto = (n: number, code = 'photos.not_fetched') => ({file: id(n), object: 'custom:visit', record: 'r1', field: 'custom:photos', kind: 'photo' as const, at: '2026-12-24T11:42:00Z', code});
const drawing = (name: string, x: number, pointerId = 1) => document.querySelector('canvas')?.dispatchEvent(new PointerEvent(name, {bubbles: true, pointerId, clientX: x, clientY: 20}));
const mark = () => act(async () => { drawing('pointerdown', 10); drawing('pointermove', 60); drawing('pointerup', 60); });

describe('adding photos', () => {
  it('says so while it goes on, and takes no second tap', async () => {
    const shown = world();
    const answer = later<Awaited<ReturnType<FilesClient['add']>>>();
    shown.files.add.mockReturnValue(answer.promise);
    await show(shown);
    const said = document.querySelector('.file-section [role="status"]');
    expect(said?.textContent).toBe('');
    await twice('Choose photos');
    expect(shown.files.add).toHaveBeenCalledTimes(1);
    expect(said?.textContent).toBe('Adding photos…');
    for (const name of ['Take photo', 'Choose photos']) expect(button(name).getAttribute('aria-disabled')).toBe('true');
    expect(button('Choose photos').getAttribute('aria-busy')).toBe('true');
    expect(button('Take photo').getAttribute('aria-busy')).toBeNull();
    await answer.give({cancelled: true, added: 0, kept: 0, problems: []});
    expect(said?.textContent).toBe('');
    expect(button('Take photo').getAttribute('aria-disabled')).toBeNull();
  });

  it('says that a rule keeps the camera off, not that the member did', async () => {
    const shown = world();
    shown.files.add.mockRejectedValueOnce(new FileProblem('photos.restricted'));
    await show(shown);
    await press('Take photo');
    expect(document.querySelector('.file-section [role="alert"]')?.textContent).toContain('turned off on this phone by a restriction');
    expect(text()).not.toContain('Allow it in');
  });
});

describe('a photo that was lost', () => {
  const both = (shown: World, open = true) => act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><FilesLocked locked={false}><FilesContext.Provider value={shown.files}><RefusedImages routeOf={() => '/o'} nameOf={async (_, record) => names[record] ?? null} onNavigate={() => undefined} />{open && <ObjectRecordPage client={shown.client} apiName="custom:visit" recordId="r1" onNavigate={() => undefined} />}</FilesContext.Provider></FilesLocked></LanguageProvider>); });
  /** What the records are called that the member can open. */
  const names: Record<string, string> = {r2: 'Boiler', r3: 'Gate'};
  const notice = () => document.querySelector('.refused-images');

  it('is told of where it was added, and not by the notice as well', async () => {
    const shown = world();
    const answer = later<Awaited<ReturnType<FilesClient['add']>>>();
    shown.files.add.mockReturnValue(answer.promise);
    // Not being able to say that it was seen tells nobody twice either.
    shown.files.seen.mockRejectedValue(new FileProblem(''));
    await both(shown);
    await settle();
    await press('Choose photos');
    // The app has it before the answer is here.
    shown.state.way = {waiting: [], refused: [refusedPhoto(24)]};
    await act(async () => { filesChanged(); });
    await settle();
    expect(notice()).toBeNull();
    await answer.give({cancelled: false, added: 0, kept: 0, problems: [{code: 'photos.not_fetched', file: id(24)}]});
    expect(shown.files.seen).toHaveBeenCalledWith(id(24));
    expect(text()).toContain('1 photo was not added.');
    await act(async () => { filesChanged(); });
    await settle();
    expect(notice()).toBeNull();
  });

  it('is told of by the notice when the member has gone elsewhere', async () => {
    const shown = world();
    const answer = later<Awaited<ReturnType<FilesClient['add']>>>();
    shown.files.add.mockReturnValue(answer.promise);
    await both(shown);
    await settle();
    await press('Choose photos');
    await both(shown, false);
    shown.state.way = {waiting: [], refused: [refusedPhoto(2)]};
    await answer.give({cancelled: false, added: 0, kept: 0, problems: [{code: 'photos.not_fetched', file: id(2)}]});
    expect(shown.files.seen).not.toHaveBeenCalled();
    expect(notice()?.textContent).toContain('A photo could not be saved');
  });

  it('says again that it was told of, until the app has heard it', async () => {
    const shown = world();
    shown.files.add.mockResolvedValueOnce({cancelled: false, added: 0, kept: 0, problems: [{code: 'photos.not_fetched', file: id(25)}]});
    shown.state.way = {waiting: [], refused: [refusedPhoto(25), refusedPhoto(5)]};
    // Locked at that moment.
    shown.files.seen.mockRejectedValue(new FileProblem('storage.workspace_locked'));
    await both(shown);
    await settle();
    await press('Choose photos');
    await settle();
    const before = shown.files.seen.mock.calls.length;
    await settle();
    // It asks at the next look, and not over and over.
    expect(shown.files.seen.mock.calls.length).toBe(before);
    const answer = later<void>();
    shown.files.seen.mockClear();
    shown.files.seen.mockImplementation(async file => { await answer.promise; shown.state.way = {waiting: [], refused: shown.state.way.refused.filter(one => one.file !== file)}; });
    await act(async () => { filesChanged(); });
    await settle();
    await act(async () => { filesChanged(); });
    await settle();
    expect(shown.files.seen.mock.calls).toEqual([[id(25)]]);
    await answer.give();
    await act(async () => { filesChanged(); });
    await settle();
    expect(shown.files.seen).toHaveBeenCalledTimes(1);
    // One that no page told of is the notice's, and is not hidden for the member.
    expect(all('.refused-images [role="alert"]')).toHaveLength(1);
  });

  it('hides one notice for each press, however quick the second', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [refusedPhoto(3), refusedPhoto(4)]};
    await both(shown, false);
    await settle();
    clock += 1000;
    await twice('Hide this notice');
    await press('Hide this notice');
    expect(shown.files.seen.mock.calls).toEqual([[id(3)]]);
    clock += 1000;
    await press('Hide this notice');
    expect(shown.files.seen.mock.calls).toEqual([[id(3)], [id(4)]]);
  });

  it('says which record each notice and its buttons are about', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [{...refusedPhoto(3), record: 'r2'}, {...refusedPhoto(4), record: 'r3'}, refusedPhoto(5)]};
    await both(shown, false);
    await settle();
    expect(all('.refused-images .ui-alert').map(one => /Boiler|Gate/.exec(plain(one.textContent))?.[0])).toEqual(['Boiler', 'Gate', undefined]);
    expect(named('Hide this notice: Boiler')).toBeDefined();
    expect(named('Hide this notice: Gate')).toBeDefined();
    expect(all('.refused-images a').map(one => plain(one.getAttribute('aria-label') ?? ''))).toEqual(['Open the record: Boiler', 'Open the record: Gate', '']);
  });

  it('keeps the focus among the notices, then gives it to the page', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [{...refusedPhoto(3), record: 'r2'}, {...refusedPhoto(4), record: 'r3'}]};
    await act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><FilesContext.Provider value={shown.files}><main id="main-content"><RefusedImages routeOf={() => '/o'} nameOf={async (_, record) => names[record] ?? null} onNavigate={() => undefined} /><h1 tabIndex={-1}>Today</h1></main></FilesContext.Provider></LanguageProvider>); });
    await settle();
    for (const [name, next] of [['Boiler', notice()], ['Gate', document.querySelector('h1')]] as const) {
      clock += 1000;
      button(`Hide this notice: ${name}`).focus();
      await press(`Hide this notice: ${name}`);
      expect(document.activeElement).toBe(next);
    }
  });

  it('says that a notice could not be hidden on that notice alone', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [{...refusedPhoto(3), record: 'r2'}, {...refusedPhoto(4), record: 'r3'}]};
    shown.files.seen.mockRejectedValueOnce(new Error('no answer'));
    await both(shown, false);
    await settle();
    clock += 1000;
    await press('Hide this notice: Gate');
    expect(all('.refused-images .ui-alert').map(one => plain(one.textContent).includes('could not be hidden'))).toEqual([false, true]);
  });
});

describe('two taps for one', () => {
  it('removes one photo, not the one that took its place', async () => {
    const shown = world({'custom:photos': [photo(1), photo(2), photo(3)]});
    await show(shown);
    await press('Photo 1 of 3');
    clock += 1000;
    await twice('Remove photo 1 of 3');
    await press('Remove photo 1 of 2');
    expect(shown.client.updateRecord).toHaveBeenCalledTimes(1);
    expect(shown.state.record.values['custom:photos']).toHaveLength(2);
    clock += 1000;
    await press('Remove photo 1 of 2');
    expect(shown.state.record.values['custom:photos']).toHaveLength(1);
  });

  it('puts one photo back', async () => {
    const shown = world();
    const entry = (n: number) => ({file: photo(n), removedAt: '2026-12-24T10:00:00Z', erasedFrom: '2027-01-08T10:00:00Z'});
    shown.state.removed = [entry(1), entry(2)];
    shown.files.putBack.mockImplementation(async (_, file) => { shown.state.removed = shown.state.removed.filter(one => one.file.id !== file); });
    await show(shown);
    await press('2 removed photos');
    clock += 1000;
    await twice('Put back removed photo 1, removed 24 December 2026');
    await press('Put back removed photo 1, removed 24 December 2026');
    expect(shown.files.putBack).toHaveBeenCalledTimes(1);
  });

  it('sends one signature', async () => {
    const shown = world();
    const answer = later<void>();
    shown.files.sign.mockReturnValue(answer.promise);
    await show(shown);
    await press('Get signature');
    await mark();
    await type('João');
    await twice('Save signature');
    expect(shown.files.sign).toHaveBeenCalledTimes(1);
    // Nor is it drawn on or cleared while it is on its way.
    await press('Clear');
    expect(document.querySelector('canvas')?.getAttribute('aria-label')).toBe('Signature area, signed');
    // Nor does the name take what the save does not have.
    expect(document.querySelector<HTMLInputElement>('.file-screen input')?.readOnly).toBe(true);
    await answer.give();
  });

  it('saves one caption', async () => {
    const shown = world({'custom:photos': [photo(1), photo(2)]});
    await show(shown);
    await press('Photo 1 of 2');
    await type('Mine');
    await twice('Next photo');
    expect(shown.client.updateRecord).toHaveBeenCalledTimes(1);
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('2 of 2');
  });
});

describe('the whole screen', () => {
  it('takes no more of a caption while it is saved, and takes it again if it was refused', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    await press('Photo 1 of 1');
    await type('Mine');
    const box = () => document.querySelector<HTMLInputElement>('.file-screen input');
    expect(box()?.readOnly).toBe(false);
    let refuse: (reason: Error) => void = () => undefined;
    shown.client.updateRecord.mockReturnValueOnce(new Promise((_, reject) => { refuse = reject; }));
    await press('Done');
    // What was typed now would go with the screen: the save has the earlier text.
    expect(box()?.readOnly).toBe(true);
    expect(box()?.value).toBe('Mine');
    await act(async () => { refuse(new ObjectsApiError('unavailable', 'storage.workspace_locked')); });
    await settle();
    expect(box()?.readOnly).toBe(false);
    expect(box()?.value).toBe('Mine');
  });

  it('keeps what was typed when a removal is refused', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    await press('Photo 1 of 1');
    await type('Not saved yet');
    shown.client.updateRecord.mockRejectedValueOnce(new ObjectsApiError('unavailable', 'storage.workspace_locked'));
    clock += 1000;
    await press('Remove photo 1 of 1');
    expect(document.querySelector('.file-screen [role="alert"]')?.textContent).toContain('files are locked');
    expect(document.querySelector<HTMLInputElement>('.file-screen input')?.value).toBe('Not saved yet');
  });

  it('is left by Back and by Escape, each saving the caption', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    const history = historyOf();
    await show(shown);
    await press('Photo 1 of 1');
    expect(history.over()).toBe(1);
    await type('One');
    await history.back();
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
    await press('Photo 1 of 1, One');
    await type('Two');
    const escape = new Event('cancel', {cancelable: true});
    await act(async () => { screen()?.dispatchEvent(escape); });
    await settle();
    expect(escape.defaultPrevented).toBe(true);
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
    expect(shown.client.updateRecord).toHaveBeenCalledTimes(2);
  });

  it('stays, and stays the first thing Back leaves, while it cannot be left', async () => {
    const shown = world({'custom:photos': [photo(1)]});
    const history = historyOf();
    await show(shown);
    await press('Photo 1 of 1');
    await type('Bad');
    shown.client.updateRecord.mockRejectedValue(new ObjectsApiError('unavailable', 'x'));
    for (let time = 0; time < 2; time += 1) {
      await history.back();
      expect(screen()).not.toBeNull();
      expect(history.over()).toBe(1);
      expect(document.querySelector<HTMLInputElement>('.file-screen input')?.value).toBe('Bad');
    }
    await press('Leave without saving it');
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
  });

  it('is not left while a signature is being saved', async () => {
    const shown = world();
    const history = historyOf();
    const answer = later<void>();
    shown.files.sign.mockReturnValue(answer.promise);
    await show(shown);
    await press('Get signature');
    await mark();
    await type('João');
    await press('Save signature');
    for (let time = 0; time < 2; time += 1) {
      await history.back();
      expect(screen()).not.toBeNull();
      expect(named('Keep signing')).toBeUndefined();
      expect(history.over()).toBe(1);
    }
    await answer.give();
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
  });

  const ways: [string, (history: ReturnType<typeof historyOf>) => Promise<unknown>][] = [
    ['its way back', () => press('Visit')],
    ['Back, and a swipe back', history => history.back()],
    ['Escape', async () => { await act(async () => { screen()?.dispatchEvent(new Event('cancel', {cancelable: true})); }); await settle(); }],
  ];
  it.each(ways)('asks before a signature begun is left by %s', async (_, leave) => {
    const shown = world();
    const history = historyOf();
    await show(shown);
    await press('Get signature');
    await mark();
    await leave(history);
    expect(text()).toContain('Leave without saving the signature?');
    expect(document.activeElement).toBe(button('Keep signing'));
    clock += 1000;
    await press('Keep signing');
    expect(named('Keep signing')).toBeUndefined();
    expect(document.querySelector('canvas')?.getAttribute('aria-label')).toBe('Signature area, signed');
    expect(history.over()).toBe(1);
    await leave(history);
    await answerYes('Leave without saving');
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
    expect(shown.files.sign).not.toHaveBeenCalled();
  });

  it('asks for a name alone and for a mark too small to save, and takes Back for no', async () => {
    const history = historyOf();
    await show(world());
    await press('Get signature');
    await type('João');
    await history.back();
    expect(named('Keep signing')).toBeDefined();
    await history.back();
    expect(named('Keep signing')).toBeUndefined();
    expect(document.querySelector<HTMLInputElement>('.file-screen input')?.value).toBe('João');
    expect(history.over()).toBe(1);
    await type(' ');
    await act(async () => { drawing('pointerdown', 10); });
    await history.back();
    expect(named('Keep signing')).toBeDefined();
  });

  it('asks nothing when nothing would be lost', async () => {
    const shown = world();
    await show(shown);
    await press('Get signature');
    await mark();
    await type('João');
    await press('Clear');
    await type('');
    await press('Visit');
    expect(screen()).toBeNull();
    // An empty one goes under the cover too.
    await press('Get signature');
    await show(shown, {locked: true});
    await press('Visit');
    expect(screen()).toBeNull();
  });

  it('keeps a signature begun when Back comes under the cover of a locked phone', async () => {
    const shown = world();
    const history = historyOf();
    await show(shown);
    await press('Get signature');
    await mark();
    await show(shown, {locked: true});
    for (const leave of [() => history.back(), () => press('Visit')]) {
      await leave();
      expect(screen()).not.toBeNull();
      expect(text()).not.toContain('Leave without saving the signature?');
      expect(history.over()).toBe(1);
    }
    await show(shown);
    expect(document.querySelector('canvas')?.getAttribute('aria-label')).toBe('Signature area, signed');
    await history.back();
    expect(named('Keep signing')).toBeDefined();
  });

  it('leaves nothing in the history of the question before it', async () => {
    const history = historyOf();
    await show(world({'custom:signature': signed}));
    await press('Replace the signature of João Ferreira');
    expect(history.over()).toBe(1);
    await answerYes('Get a new signature');
    expect(document.querySelector('canvas')).not.toBeNull();
    expect(history.over()).toBe(1);
    await history.back();
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
  });

  it.each([['a photo', {'custom:photos': [photo(1)]}, 'Photo 1 of 1', null], ['a signature after its question', {'custom:signature': signed}, 'Replace the signature of João Ferreira', 'Get a new signature']] as const)('is left by the first Back when an entry of an earlier screen is still there: %s', async (_, values, opens, answer) => {
    const history = historyOf();
    const shown = world(values);
    await show(shown);
    // As after a reload or Forward: the entry is there, and no screen.
    await press(opens);
    if (answer) await answerYes(answer);
    const left = window.history.state as unknown;
    await history.back();
    window.history.pushState(left, '');
    await press(opens);
    if (answer) await answerYes(answer);
    expect(history.over()).toBe(2);
    await history.back();
    expect(screen()).toBeNull();
    expect(history.over()).toBe(1);
  });

  it('has one entry when React takes it away and shows it again at once', async () => {
    const history = historyOf();
    await act(async () => { root.render(<StrictMode>{page(world({'custom:photos': [photo(1)]}))}</StrictMode>); });
    await settle(); await settle();
    await press('Photo 1 of 1');
    expect(history.over()).toBe(1);
    await history.back();
    expect(screen()).toBeNull();
    expect(history.over()).toBe(0);
  });

  it('adds nothing to the history of a page the member went to', async () => {
    const history = historyOf();
    await show(world({'custom:photos': [photo(1)]}));
    await press('Photo 1 of 1');
    const from = window.location.href;
    const push = vi.mocked(window.history.pushState);
    push.mockClear();
    try {
      window.location.hash = '#elsewhere';
      await history.back();
      expect(screen()).toBeNull();
      expect(push).not.toHaveBeenCalled();
      expect(history.over()).toBe(0);
    } finally { window.location.href = from; }
  });

  it('gives the focus back to what opened it', async () => {
    await show(world({'custom:photos': [photo(1), photo(2)]}));
    // A tap gives a button no focus on an iPhone.
    await press('Photo 2 of 2');
    button('Done').focus();
    await press('Done');
    expect(document.activeElement).toBe(button('Photo 2 of 2'));
  });

  it('gives the focus to the heading when what opened it has gone', async () => {
    const shown = world({'custom:photos': [photo(1), photo(2)]});
    await show(shown);
    const headings = all('.file-section > h2');
    button('Photo 2 of 2').focus();
    await press('Photo 2 of 2');
    clock += 1000;
    await press('Remove photo 2 of 2');
    button('Done').focus();
    await press('Done');
    expect(document.activeElement).toBe(headings[0]);
    button('Get signature').focus();
    await press('Get signature');
    await mark();
    await type('João');
    button('Save signature').focus();
    await press('Save signature');
    expect(named('Get signature')).toBeUndefined();
    expect(document.activeElement).toBe(headings[1]);
  });

  it('opens nothing over the cover of a locked phone', async () => {
    const opened = vi.spyOn(HTMLDialogElement.prototype, 'showModal');
    const screens = () => opened.mock.contexts.filter(one => (one as HTMLElement).classList.contains('file-screen')).length;
    const shown = world({'custom:photos': [photo(1)]});
    await show(shown);
    await show(shown, {locked: true});
    await press('Photo 1 of 1');
    expect(screens()).toBe(0);
    await show(shown);
    expect(screens()).toBe(1);
  });

  it('names the photo once', async () => {
    await show(world({'custom:photos': [photo(1, 'Before'), photo(2)]}));
    await press('Photo 1 of 2, Before');
    expect(plain(document.querySelector('.file-screen img')?.getAttribute('alt'))).toBe('Photo 1 of 2, Before');
    expect(plain(screen()?.textContent)).not.toContain('Photo 1 of 2');
    // Another photo is announced by its place among them.
    expect(document.querySelector('.file-screen__position')?.getAttribute('aria-live')).toBe('polite');
    await act(async () => { document.querySelector('.file-screen img')?.dispatchEvent(new Event('error')); });
    await settle();
    const damaged = [...document.querySelectorAll('.file-screen p, .file-screen span')].filter(one => one.children.length === 0 && !one.closest('[aria-hidden="true"]') && (one.textContent ?? '').includes('missing or damaged'));
    expect(damaged).toHaveLength(1);
    expect(damaged[0].closest('[aria-live]')).not.toBeNull();
  });

  it('takes a pinch for no swipe', async () => {
    await show(world({'custom:photos': [photo(1), photo(2)]}));
    await press('Photo 1 of 2');
    const stage = document.querySelector('.photo-viewer__stage');
    const send = (name: string, touches: number, clientX: number) => { const event = new Event(name, {bubbles: true}); Object.assign(event, {touches: Array.from({length: touches}, () => ({clientX, clientY: 200})), changedTouches: [{clientX, clientY: 200}]}); stage?.dispatchEvent(event); };
    await act(async () => { send('touchstart', 1, 300); send('touchstart', 2, 300); send('touchend', 1, 100); send('touchend', 0, 100); });
    await settle();
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('1 of 2');
  });
});

describe('a locked phone', () => {
  it('is asked for nothing about files', async () => {
    const shown = world({'custom:photos': [photo(1)], 'custom:signature': signed});
    await show(shown, {locked: true});
    await act(async () => { filesChanged(); });
    await settle();
    const asked = () => [shown.files.offered, shown.files.removedPhotos, shown.files.removedSignatures, shown.files.onTheirWay, shown.files.changes].map(one => one.mock.calls.length > 0);
    expect(asked()).toEqual([false, false, false, false, false]);
    await show(shown);
    expect(asked()).toEqual([true, true, true, true, true]);
  });
});

describe('the space to sign', () => {
  it('sends the version it was opened on, though the page has read the record again since', async () => {
    const shown = world();
    shown.state.way = {waiting: [{...refusedPhoto(1), code: undefined} as never], refused: []};
    await show(shown);
    await press('Get signature');
    await mark();
    await type('João');
    shown.state.way = {waiting: [], refused: []};
    shown.put({'custom:photos': [photo(1)]});
    await act(async () => { filesChanged(); });
    await settle();
    expect(named('Photo 1 of 1')).toBeDefined();
    await press('Save signature');
    expect(shown.files.sign.mock.calls[0]?.[1]).toMatchObject({shownVersion: 3});
  });

  /** What was drawn last on the canvas, as points. */
  const pen = () => {
    let points: [number, number][] = [];
    const context = new Proxy({}, {get: (_, name) => name === 'clearRect' ? () => { points = []; } : name === 'moveTo' || name === 'lineTo' ? (x: number, y: number) => { points.push([x, y]); } : () => undefined, set: () => true});
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as never);
    return () => points;
  };

  it('is signed with one finger: a palm beside it draws nothing', async () => {
    const points = pen();
    await show(world());
    await press('Get signature');
    await act(async () => { drawing('pointerdown', 10); drawing('pointerdown', 200, 2); drawing('pointermove', 60); drawing('pointermove', 250, 2); drawing('pointerup', 250, 2); drawing('pointermove', 70); drawing('pointerup', 70); });
    expect(points().map(([x]) => x)).toEqual([10, 60, 70]);
  });

  it('keeps the signature in its shape when the phone turns', async () => {
    const points = pen();
    let turned: () => void = () => undefined;
    vi.stubGlobal('ResizeObserver', class { constructor(tell: () => void) { turned = tell; } observe() {} disconnect() {} });
    const size = {width: 300, height: 200};
    vi.spyOn(HTMLCanvasElement.prototype, 'clientWidth', 'get').mockImplementation(() => size.width);
    vi.spyOn(HTMLCanvasElement.prototype, 'clientHeight', 'get').mockImplementation(() => size.height);
    await show(world());
    await press('Get signature');
    await mark();
    expect(points()).toEqual([[10, 20], [60, 20]]);
    Object.assign(size, {width: 600, height: 100});
    await act(async () => { turned(); });
    expect(points()).toEqual([[5, 10], [30, 10]]);
    vi.unstubAllGlobals();
  });
});

describe('what changed since another signature', () => {
  it('is not said of this one', async () => {
    const shown = world({'custom:signature': signed});
    shown.files.changes.mockResolvedValue({signature: id(8), fields: ['custom:notes'], unrecorded: true});
    await show(shown);
    expect(text()).not.toContain('Changed after signing');
    expect(text()).not.toContain('No history was kept');
  });
});
