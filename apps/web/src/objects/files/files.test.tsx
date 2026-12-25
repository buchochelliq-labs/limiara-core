// @vitest-environment happy-dom
import {act} from 'react';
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
import {WAITING_LOOK_MS} from './useOnTheirWay';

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
    shown.files.add.mockResolvedValueOnce({cancelled: false, added: 0, kept: 0, problems: ['photos.not_fetched', 'photos.not_fetched', 'photos.too_large']});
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
    expect(text()).toContain('1 photo is still being saved.');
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
    await press('Remove photo 2 of 2');
    expect(shown.client.updateRecord).toHaveBeenCalledWith('custom:visit', 'r1', 3, {'custom:photos': [{id: id(1)}]});
    expect(plain(document.querySelector('.file-screen__position')?.textContent)).toBe('1 of 1');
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
    await press('Delete removed photo 1 now, removed 24 December 2026');
    expect(shown.files.erase).not.toHaveBeenCalled();
    clock += 1000;
    await press('Cancel');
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
    expect(text()).toContain('The signature is still being saved.');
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

describe('an image refused in the background', () => {
  it('is told of on any page until the member hides it', async () => {
    const shown = world();
    shown.state.way = {waiting: [], refused: [{file: id(1), object: 'custom:visit', record: 'r1', field: 'custom:photos', kind: 'photo', at: '2026-12-24T11:42:00Z', code: 'records.too_many_files'}]};
    const go = vi.fn();
    await act(async () => { root.render(<LanguageProvider preferred={['en-GB']}><FilesContext.Provider value={shown.files}><RefusedImages routeOf={(object, record) => `/o/${object}/${record}`} onNavigate={go} /></FilesContext.Provider></LanguageProvider>); });
    await settle();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('A photo could not be saved');
    expect(text()).toContain('No more photos fit here.');
    await act(async () => { document.querySelector<HTMLAnchorElement>('.refused-images a')?.click(); });
    expect(go).toHaveBeenCalledWith('/o/custom:visit/r1');
    await press('Hide this notice');
    expect(shown.files.seen).toHaveBeenCalledWith(id(1));
    expect(document.querySelector('[role="alert"]')).toBeNull();
  });
});
