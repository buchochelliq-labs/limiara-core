// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {createFixtureObjectsClient, createObjectsApiClient, ObjectsApiError, type ObjectsClient} from './api';
import {useFieldDelete} from './FieldDelete';
import {OnlyHereContext} from '../shell/onlyHere';
import {ObjectManagerDetail} from './ObjectManager';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let onlyHere = false;
let root: Root;
let container: HTMLDivElement;
let clock: number;
beforeEach(() => {
  onlyHere = false;
  clock = 0;
  vi.spyOn(performance, 'now').mockImplementation(() => clock);
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); vi.useRealTimers(); vi.restoreAllMocks(); });

const settle = () => act(async () => { for (let turn = 0; turn < 6; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const words = (element: Element | null | undefined) => (element?.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? words(item)) === name);
const question = () => container.querySelector<HTMLDialogElement>('dialog.ui-question');
const says = () => [...question()?.querySelectorAll('h2, p, button') ?? []].map(words);
const notice = () => words(container.querySelector('.object-page__notice'));
const status = () => words(container.querySelector('.sr-only[role="status"]'));
async function press(name: string) {
  const found = button(name);
  if (!found) throw new Error(`no button ${name}`);
  found.focus();
  await act(async () => { found.click(); });
  await settle();
}
/** Reads the question for long enough, then answers. */
async function answer(name: string) {
  clock += 1000;
  const found = [...question()?.querySelectorAll('button') ?? []].find(item => words(item) === name);
  if (!found) throw new Error(`no answer ${name} in ${says().join(' | ')}`);
  await act(async () => { found.click(); });
  await settle();
}

const label = 'Site <b>photos</b>';
async function open(files: number | Error, {language = 'en-GB', quickActions = 0} = {}) {
  const client = createFixtureObjectsClient();
  const created = await client.createField('custom:project', {name: 'site', label, field_type: 'text'});
  const mocks = {
    previewFieldDeletion: vi.spyOn(client, 'previewFieldDeletion').mockImplementation(async () => { if (files instanceof Error) throw files; return {files, quickActions}; }),
    deleteField: vi.spyOn(client, 'deleteField'),
    describe: vi.spyOn(client, 'describe'),
  };
  await show(client, language);
  return {client, version: created.version, ...mocks};
}
async function show(client: ObjectsClient, language = 'en-GB') {
  await act(async () => { root.render(<LanguageProvider preferred={[language]}><OnlyHereContext.Provider value={onlyHere}><ObjectManagerDetail client={client} apiName="custom:project" onNavigate={() => undefined} /></OnlyHereContext.Provider></LanguageProvider>); });
  await vi.waitFor(async () => { await settle(); if (!button(`Delete ${label}`)) throw new Error('not yet'); });
}
const ask = () => press(`Delete ${label}`);
const values = 'Its values will no longer show on any record.';
const undo = 'This cannot be undone.';

describe('deleting a field asks first', () => {
  it('names the field as inert text and says what happens to its values; without files it speaks of none', async () => {
    const {previewFieldDeletion, deleteField, version} = await open(0);
    await ask();
    expect(previewFieldDeletion).toHaveBeenCalledWith('custom:project', 'custom:site', expect.any(AbortSignal));
    expect(says()).toEqual([`Delete the field “${label}”?`, `${values} ${undo}`, 'Delete field', 'Cancel']);
    expect(question()?.querySelector('h2 bdi')?.textContent).toBe(label);
    expect(question()?.querySelector('b')).toBeNull();
    expect(words(document.activeElement)).toBe('Cancel');
    expect(deleteField).not.toHaveBeenCalled();
    await answer('Delete field');
    expect(deleteField.mock.calls).toEqual([['custom:project', 'custom:site', version, expect.any(AbortSignal)]]);
    expect(notice()).toBe(`${label} was deleted. Its values no longer show on records.`);
    await vi.waitFor(async () => { await settle(); expect(document.activeElement?.id).toBe('fields-heading'); });
    expect(button(`Delete ${label}`)).toBeUndefined();
  });

  it('says how many files are erased, and when', async () => {
    await open(1);
    await ask();
    expect(says()[1]).toBe('1 file goes with it, and is erased after 15 days.');
    await answer('Cancel');
    act(() => root.unmount());
    root = createRoot(container);
    await open(1240);
    await ask();
    expect(says()).toEqual([`Delete the field “${label}”?`, '1,240 files go with it, and are erased after 15 days.', `${values} ${undo}`, 'Delete field', 'Cancel']);
  });

  it('gives no exact day in a workspace kept only on this device, which erases them on its own date', async () => {
    onlyHere = true;
    await open(2);
    await ask();
    expect(says()[1]).toBe('2 files go with it, and are erased after at least 15 days.');
  });

  it('says so when they could not be counted, claims nothing, and can still be answered', async () => {
    for (const reason of [new ObjectsApiError('unavailable'), new ObjectsApiError('denied', 'auth.permission_denied'), new ObjectsApiError('missing')]) {
      const {deleteField} = await open(reason);
      await ask();
      expect(says()[1], reason.reason).toBe('What goes with it could not be checked. Any files are erased after 15 days, and quick actions that need this field are deleted with it.');
      await answer('Delete field');
      expect(deleteField).toHaveBeenCalledTimes(1);
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('gives no exact day either when they could not be counted there', async () => {
    onlyHere = true;
    await open(new ObjectsApiError('unavailable'));
    await ask();
    expect(says()[1]).toBe('What goes with it could not be checked. Any files are erased after at least 15 days, and quick actions that need this field are deleted with it.');
  });

  it('does not wait for a count that never comes', async () => {
    const {previewFieldDeletion} = await open(0);
    let given: AbortSignal | undefined;
    previewFieldDeletion.mockImplementation((_object, _field, signal) => { given = signal; return new Promise(() => undefined); });
    vi.useFakeTimers();
    await act(async () => { button(`Delete ${label}`)!.click(); });
    expect(status()).toBe('Checking what goes with the field…');
    expect(button(`Delete ${label}`)?.getAttribute('aria-busy')).toBe('true');
    await act(async () => { await vi.advanceTimersByTimeAsync(4_900); });
    expect(question()).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(200); });
    expect(says()[1]).toContain('could not be checked');
    expect(given?.aborted).toBe(true);
    expect(status()).toBe('');
  });

  it('is no by Cancel, Escape, Back and a tap beside it, and gives the focus back', async () => {
    const {deleteField} = await open(2);
    const ways: Record<string, () => void> = {
      cancel: () => [...question()!.querySelectorAll('button')].at(-1)!.click(),
      escape: () => question()!.dispatchEvent(new Event('cancel', {cancelable: true})),
      back: () => window.dispatchEvent(new PopStateEvent('popstate')),
      beside: () => question()!.click(),
    };
    for (const [way, no] of Object.entries(ways)) {
      await ask();
      expect(question(), way).not.toBeNull();
      clock += 1000;
      await act(async () => { no(); });
      await settle();
      expect(question(), way).toBeNull();
      expect(document.activeElement?.getAttribute('aria-label'), way).toBe(`Delete ${label}`);
    }
    expect(deleteField).not.toHaveBeenCalled();
  });

  it('counts once for two taps, and deletes once for two answers', async () => {
    const {previewFieldDeletion, deleteField} = await open(2);
    let finish: () => void = () => undefined;
    deleteField.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    await act(async () => { button(`Delete ${label}`)!.click(); button(`Delete ${label}`)!.click(); });
    await settle();
    expect(previewFieldDeletion).toHaveBeenCalledTimes(1);
    // The second of two quick taps lands on the question.
    await act(async () => { button('Delete field')!.click(); });
    expect(deleteField).not.toHaveBeenCalled();
    clock += 1000;
    const yes = button('Delete field')!;
    await act(async () => { yes.click(); yes.click(); });
    expect(status()).toBe('Deleting the field…');
    // Nor does the row take another while it goes.
    await ask();
    expect(question()).toBeNull();
    await act(async () => { finish(); });
    await settle();
    expect(deleteField).toHaveBeenCalledTimes(1);
  });

  it('says why it was not deleted, and keeps the focus on its button', async () => {
    const {deleteField, describe: described} = await open(0);
    const before = described.mock.calls.length;
    const refusals: [ObjectsApiError, string][] = [
      [new ObjectsApiError('conflict', 'objects.field_in_use'), `${label} was not deleted, because something still uses it, such as a rule, a formula, an automation or this object’s settings. Change that first.`],
      [new ObjectsApiError('denied', 'auth.permission_denied'), `${label} was not deleted, because you do not have permission.`],
      [new ObjectsApiError('unavailable'), `No clear answer came, so ${label} may or may not have been deleted. If it is still in the list, try again in a moment.`],
      [new ObjectsApiError('denied', 'sync.server_only'), `${label} was not deleted, because fields cannot be deleted in this app. Delete it in the browser instead.`],
      [new ObjectsApiError('conflict', 'objects.plugin_owned'), `${label} could not be deleted.`],
    ];
    for (const [reason, said] of refusals) {
      deleteField.mockRejectedValueOnce(reason);
      await ask();
      await answer('Delete field');
      expect(notice()).toBe(said);
      expect(document.activeElement?.getAttribute('aria-label')).toBe(`Delete ${label}`);
    }
    expect(described).toHaveBeenCalledTimes(before);
  });

  it('loads the fields again when the field changed or went meanwhile', async () => {
    for (const [reason, said] of [
      [new ObjectsApiError('conflict', 'records.version_conflict'), `${label} was not deleted, because it changed meanwhile. Check it, then try again.`],
      [new ObjectsApiError('missing', 'resource.unavailable'), `${label} is no longer here: it was already deleted, or you no longer have access to it.`],
      // The body of a success was cut off.
      [new SyntaxError('Unexpected end of JSON input'), `No clear answer came, so ${label} may or may not have been deleted. If it is still in the list, try again in a moment.`],
    ] as const) {
      const {deleteField, describe: described} = await open(0);
      const before = described.mock.calls.length;
      deleteField.mockRejectedValueOnce(reason);
      await ask();
      await answer('Delete field');
      expect(notice()).toBe(said);
      expect(described.mock.calls.length).toBeGreaterThan(before);
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('asks nothing once the member left the page', async () => {
    const {previewFieldDeletion} = await open(0);
    let given: AbortSignal | undefined;
    previewFieldDeletion.mockImplementation((_object, _field, signal) => { given = signal; return new Promise(() => undefined); });
    await ask();
    act(() => root.unmount());
    expect(given?.aborted).toBe(true);
    root = createRoot(container);
  });

  it('says how many quick actions are deleted with it', async () => {
    await open(0, {quickActions: 2});
    await ask();
    expect(says()[1]).toBe('2 quick actions need this field, and are deleted with it.');
    expect(says()).toHaveLength(5);
  });

  it('drops the question when the member starts something else, and not when they only tap the page', async () => {
    const {previewFieldDeletion} = await open(0);
    const door: (() => void)[] = [];
    const signals: (AbortSignal | undefined)[] = [];
    previewFieldDeletion.mockImplementation((_object, _field, signal) => { signals.push(signal); return new Promise(resolve => { door.push(() => resolve({files: 0, quickActions: 0})); }); });
    await ask();
    expect(words(container.querySelector('.object-delete__run'))).toBe('Checking…');
    await act(async () => { container.querySelector<HTMLElement>('h1')!.click(); });
    expect(signals[0]?.aborted).toBe(false);
    await press(`Access to ${label}`);
    expect(signals[0]?.aborted).toBe(true);
    expect([status(), container.querySelector('.object-delete__run')]).toEqual(['', null]);
    await act(async () => { door[0]!(); });
    await settle();
    expect(question()).toBeNull();
    // Typing is something else too.
    await ask();
    await act(async () => { container.querySelector('input, select')!.dispatchEvent(new Event('input', {bubbles: true})); });
    expect(signals[1]?.aborted).toBe(true);
    // So is another field's Delete, which then asks about its own.
    await ask();
    const other = [...container.querySelectorAll<HTMLElement>('[aria-labelledby="fields-heading"] [data-delete]')].find(item => item.getAttribute('data-delete') !== 'custom:site')!;
    await act(async () => { other.click(); });
    expect(signals[2]?.aborted).toBe(true);
    expect(previewFieldDeletion.mock.calls.at(-1)?.[1]).toBe(other.getAttribute('data-delete'));
    await act(async () => { door[3]!(); });
    await settle();
    expect(question()).not.toBeNull();
  });

  it('deletes the version the fields have when the question opens', async () => {
    const {client, previewFieldDeletion, deleteField, describe: described} = await open(0);
    let come: () => void = () => undefined;
    previewFieldDeletion.mockImplementation(() => new Promise(resolve => { come = () => resolve({files: 0, quickActions: 0}); }));
    let changed: () => void = () => undefined;
    const real = await client.describe('custom:project');
    vi.spyOn(client, 'updateField').mockImplementation(() => new Promise(resolve => { changed = () => resolve(real.fields[0]!); }));
    const track = container.querySelector<HTMLInputElement>(`input[aria-label="Track history of ${label}"]`);
    if (!track) throw new Error('no history column');
    // What was saved before the member asked loads the fields again while it is checked.
    await act(async () => { track.click(); });
    await ask();
    described.mockResolvedValue({...real, fields: real.fields.map(item => item.apiName === 'custom:site' ? {...item, version: 41} : item)});
    await act(async () => { changed(); });
    await settle();
    await act(async () => { come(); });
    await settle();
    deleteField.mockRejectedValueOnce(new ObjectsApiError('conflict', 'objects.field_in_use'));
    await answer('Delete field');
    expect(deleteField.mock.calls[0]?.[2]).toBe(41);
    // The button it was asked with was drawn again: the focus finds the new one.
    expect(document.activeElement?.getAttribute('aria-label')).toBe(`Delete ${label}`);
  });

  it('does not wait for a deletion that never answers', async () => {
    const {deleteField} = await open(0);
    let given: AbortSignal | undefined;
    deleteField.mockImplementation((_object, _field, _version, signal) => { given = signal; return new Promise(() => undefined); });
    await ask();
    clock += 1000;
    vi.useFakeTimers();
    await act(async () => { button('Delete field')!.click(); });
    expect(words(container.querySelector('.object-delete__run'))).toBe('Deleting…');
    const deletes = [...container.querySelectorAll('[data-delete]')];
    expect(deletes.length).toBeGreaterThan(1);
    expect(deletes.every(item => item.getAttribute('aria-disabled') === 'true')).toBe(true);
    await act(async () => { await vi.advanceTimersByTimeAsync(29_000); });
    expect(given?.aborted).toBe(false);
    await act(async () => { await vi.advanceTimersByTimeAsync(1_100); });
    expect(given?.aborted).toBe(true);
    expect(notice()).toContain('No clear answer came');
    expect([...container.querySelectorAll('[data-delete]')].some(item => item.hasAttribute('aria-disabled'))).toBe(false);
  });

  it('takes the last refusal away when it tries again, so that the same one is announced again', async () => {
    const {deleteField} = await open(0);
    let fail: () => void = () => undefined;
    deleteField.mockImplementation(() => new Promise((_, reject) => { fail = () => reject(new ObjectsApiError('conflict', 'objects.field_in_use')); }));
    for (let turn = 0; turn < 2; turn += 1) {
      await ask();
      await answer('Delete field');
      expect(words(container.querySelector('.sr-only[aria-live="polite"]:not([role])'))).toBe('');
      await act(async () => { fail(); });
      await settle();
      expect(words(container.querySelector('.sr-only[aria-live="polite"]:not([role])'))).toContain('was not deleted');
    }
  });

  it('leaves the focus with a member who moved on', async () => {
    const {deleteField} = await open(0);
    let finish: () => void = () => undefined;
    deleteField.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    await ask();
    await answer('Delete field');
    const link = container.querySelector<HTMLElement>('.page-header__breadcrumb a')!;
    link.focus();
    await act(async () => { finish(); });
    await settle();
    expect(notice()).toContain('was deleted');
    expect(document.activeElement).toBe(link);
  });

  it('says and loads nothing once the member left while it was deleted', async () => {
    const {client, deleteField, describe: described} = await open(0);
    let finish: () => void = () => undefined;
    deleteField.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const done = vi.fn();
    function Bare() { const {ask: start, view} = useFieldDelete({client, apiName: 'custom:project', fields: undefined, onStart: () => undefined, onDone: done}); return <><button onClick={event => start(site, event.currentTarget)}>start</button>{view}</>; }
    const site = (await client.describe('custom:project')).fields[0]!;
    await act(async () => { root.render(<Bare />); });
    await press('start');
    await answer('Delete field');
    expect(deleteField).toHaveBeenCalledTimes(1);
    const before = described.mock.calls.length;
    act(() => root.unmount());
    await act(async () => { finish(); });
    await settle();
    expect(done).not.toHaveBeenCalled();
    expect(described).toHaveBeenCalledTimes(before);
    root = createRoot(container);
  });

  it('asks in Portuguese', async () => {
    const client = createFixtureObjectsClient();
    await client.createField('custom:project', {name: 'site', label, field_type: 'text'});
    vi.spyOn(client, 'previewFieldDeletion').mockResolvedValue({files: 3, quickActions: 1});
    await act(async () => { root.render(<LanguageProvider preferred={['pt-PT']}><ObjectManagerDetail client={client} apiName="custom:project" onNavigate={() => undefined} /></LanguageProvider>); });
    await vi.waitFor(async () => { await settle(); if (!button(`Eliminar ${label}`)) throw new Error('not yet'); });
    await press(`Eliminar ${label}`);
    expect(says()).toEqual([`Eliminar o campo “${label}”?`, '3 ficheiros vão com ele e são apagados ao fim de 15 dias.', '1 ação rápida precisa deste campo e é eliminada com ele.', 'Os valores deixam de aparecer em todos os registos. Não é possível anular.', 'Eliminar campo', 'Cancelar']);
  });
});

describe('the count from the API', () => {
  const answering = (status: number, body: unknown) => vi.fn(async (..._args: Parameters<typeof fetch>) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}}));

  it('is asked of the field, and only a whole number is one', async () => {
    const fetcher = answering(200, {files: 12, quick_actions: 2});
    expect(await createObjectsApiClient('w1', fetcher).previewFieldDeletion('custom:project', 'custom:site photos')).toEqual({files: 12, quickActions: 2});
    expect(fetcher.mock.calls[0]?.[0]).toBe('/api/v1/workspaces/w1/objects/custom%3Aproject/fields/custom%3Asite%20photos/delete/preview');
    for (const body of [{}, {files: 3}, {files: '3', quick_actions: 0}, {files: -1, quick_actions: 0}, {files: 0, quick_actions: 1.5}, null, []]) {
      await expect(createObjectsApiClient('w1', answering(200, body)).previewFieldDeletion('custom:project', 'custom:site'), JSON.stringify(body)).rejects.toMatchObject({reason: 'unavailable'});
    }
  });
});
