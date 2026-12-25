// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AppShell} from '../shell/AppShell';
import {shellFixture} from '../shell/data';
import {createFixtureObjectsClient} from './api';
import {ObjectRecordPage} from './ObjectPages';
import {RecycleBinRemovalNotice} from './RecycleBinRemovalNotice';
import {createRemovalClient, removalFromApi, type RemovalClient, type RemovalStatus} from './removal';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const boats = {object: 'custom:boat', pluralLabel: 'Boats', records: 9, restorable: true};
const crews = {object: 'custom:crew', pluralLabel: 'Crews', records: 3, restorable: true};
const untold: RemovalStatus = {set: false, removesFrom: '2027-01-15T09:00:00Z', notice: true, bins: [boats, crews], files: []};
const boatFiles = {object: 'custom:boat', pluralLabel: 'Boats', files: 2};
const empty: RemovalStatus = {set: false, removesFrom: '2027-01-15T09:00:00Z', notice: false, bins: [], files: []};

let root: Root;
let container: HTMLDivElement;
let visible: DocumentVisibilityState;
/** Whether something else (a sheet, a menu) lies over the notice. */
let covered: boolean;
/** How far down the page the screen shows, and how far it is scrolled. */
let fold: number;
let scrolled: number;
/** The notice's parts in order, each 40 high and 10 apart. */
const parts = () => [...container.querySelectorAll('[data-removal-part]')];
const topOf = (element: Element) => 100 + 50 * parts().indexOf(element) - scrolled;
const navigated: string[] = [];

beforeEach(() => {
  vi.useFakeTimers();
  visible = 'visible';
  covered = false;
  fold = 800;
  scrolled = 0;
  navigated.length = 0;
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visible);
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    return new DOMRect(0, parts().includes(this) ? topOf(this) : 0, 300, 40);
  });
  document.elementFromPoint = (_x, y) => y < 0 || y > fold ? null : covered ? document.body : parts().find(part => y >= topOf(part) && y <= topOf(part) + 40) ?? document.body;
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function client(...answers: RemovalStatus[]) {
  let last = answers[0] ?? empty;
  const status = vi.fn(async () => last);
  const told = vi.fn(async (bins: string[], files: string[], dismissed: boolean) => {
    if (bins.length === last.bins.length && files.length === last.files.length) last = {...last, set: true, notice: last.bins.length + last.files.length > 0 && !dismissed};
    return last;
  });
  return {status, told} satisfies RemovalClient;
}

async function show(removal: RemovalClient) {
  await act(async () => { root.render(<><h1 tabIndex={-1}>Home</h1><RecycleBinRemovalNotice client={removal} onNavigate={route => navigated.push(route)} onDismissed={() => container.querySelector('h1')?.focus()} /></>); });
}
const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const become = async (state: DocumentVisibilityState) => {
  visible = state;
  await act(async () => { document.dispatchEvent(new Event('visibilitychange')); });
};
const link = (name: string) => [...container.querySelectorAll('a')].find(item => item.textContent?.includes(name));
const button = (name: string) => [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name);

describe('the notice that recycle bins are emptied (ADR 0055 §5)', () => {
  it('names each type with its count, links to the one recycle bin and says when, then reports that it was shown', async () => {
    const removal = client(untold);
    await show(removal);
    const text = (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
    expect(text).toContain('Deleted records are now removed after a time');
    expect(text).toContain('12 records in your recycle bin will be removed from January 15.');
    expect(text).toContain('Restore any you want to keep.');
    expect(container.querySelector('[role="status"]')).not.toBeNull();
    // One element holds the name and the count: apart in a flex box they lose the space between them.
    expect([...container.querySelectorAll('.removal-notice__bins > li > *')].map(part => [...part.childNodes].map(node => node.textContent))).toEqual([['Boats (9)'], ['Crews (3)']]);
    expect([...container.querySelectorAll('a')].map(item => [item.textContent, item.getAttribute('href')])).toEqual([['Open the recycle bin', '/recycle-bin']]);
    expect(removal.told).not.toHaveBeenCalled();
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
    expect(removal.told).toHaveBeenCalledWith(['custom:boat', 'custom:crew'], [], false);
    // It stays until dismissed, and is reported once.
    expect(container.textContent).toContain('Boats');
    await pass(10_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
    act(() => link('Open the recycle bin')?.click());
    expect(navigated).toEqual(['/recycle-bin']);
  });

  it('does not report while the app is in the background', async () => {
    const removal = client(untold);
    visible = 'hidden';
    await show(removal);
    await pass(60_000);
    expect(removal.told).not.toHaveBeenCalled();
    await become('visible');
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
  });

  it('does not report while something covers it', async () => {
    const removal = client(untold);
    covered = true;
    await show(removal);
    await pass(60_000);
    expect(removal.told).not.toHaveBeenCalled();
    covered = false;
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
  });

  it('does not report until its text and every type were on screen', async () => {
    for (const cut of [130, 180, 230]) {
      const removal = client(untold);
      fold = cut;
      await show(removal);
      await pass(60_000);
      expect(removal.told, `cut at ${cut}`).not.toHaveBeenCalled();
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('counts parts scrolled into view one after another, as on a small screen', async () => {
    const removal = client(untold);
    fold = 145;
    await show(removal);
    await pass(2_000);
    scrolled = 50;
    await pass(2_000);
    expect(removal.told).not.toHaveBeenCalled();
    scrolled = 100;
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
  });

  it('counts a deleted object’s records, which are not in the bin the link opens', async () => {
    await show(client({...untold, bins: [boats, {...crews, restorable: false}]}));
    expect(link('Open the recycle bin')).toBeDefined();
    expect(container.textContent?.replace(/[\u2066-\u2069]/g, '')).toContain('Crews (3): can no longer be restored');
    expect(container.textContent).toContain('Restore any you want to keep.');
    act(() => root.unmount());
    root = createRoot(container);
    await show(client({...untold, bins: [{...crews, restorable: false}]}));
    expect(container.textContent).not.toContain('Restore any');
    expect(link('Open the recycle bin')).toBeUndefined();
  });

  it('names files that wait to be erased, and reports them once they too were on screen', async () => {
    const removal = client({...untold, bins: [boats], files: [boatFiles, {object: 'custom:crew', pluralLabel: 'Crews', files: 1}]});
    // The last type of files is below the fold.
    fold = 290;
    await show(removal);
    const text = (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
    expect(text).toContain('Deleted records are now removed after a time');
    expect(text).toContain('9 records in your recycle bin will be removed from January 15.');
    expect(text).toContain('3 files no longer on a record will be erased from January 15.');
    expect([...container.querySelectorAll('ul')].map(list => [list.getAttribute('aria-label'), [...list.querySelectorAll('li')].map(item => item.textContent?.replace(/[\u2066-\u2069]/g, ''))])).toEqual([
      ['Records by type', ['Boats (9)']],
      ['Files by type of record', ['Boats: 2 files', 'Crews: 1 file']],
    ]);
    await pass(60_000);
    expect(removal.told).not.toHaveBeenCalled();
    scrolled = 50;
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledWith(['custom:boat'], ['custom:boat', 'custom:crew'], false);
  });

  it('is shown for files alone, with no bin to open', async () => {
    const removal = client({...untold, bins: [], files: [boatFiles]});
    await show(removal);
    const text = (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
    expect(text).toContain('Files no longer on a record are now erased after a time');
    expect(text).toContain('2 files no longer on a record will be erased from January 15.');
    expect(text).not.toContain('recycle bin');
    expect(text).not.toContain('Restore any');
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledWith([], ['custom:boat'], false);
    await act(async () => { button('Hide this notice')?.click(); });
    expect(removal.told).toHaveBeenLastCalledWith([], ['custom:boat'], true);
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('does not report files alone until their text and every type were on screen', async () => {
    for (const cut of [130, 180]) {
      const removal = client({...untold, bins: [], files: [boatFiles]});
      fold = cut;
      await show(removal);
      await pass(60_000);
      expect(removal.told, `cut at ${cut}`).not.toHaveBeenCalled();
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it('reports nothing it does not show, whatever the answer names', async () => {
    const removal = client({...untold, notice: false, bins: [], files: [boatFiles]});
    await show(removal);
    await pass(60_000);
    expect(container.querySelector('[role="status"]')).toBeNull();
    expect(removal.told).not.toHaveBeenCalled();
  });

  it('keeps a right-to-left label from reordering the count beside it', async () => {
    await show(client({...untold, bins: [boats], files: [{...boatFiles, pluralLabel: 'قوارب'}]}));
    expect([...container.querySelectorAll('.removal-notice__bins bdi')].map(label => label.textContent)).toEqual(['Boats', 'قوارب']);
  });

  it('does not count a glimpse', async () => {
    const removal = client(untold);
    await show(removal);
    await pass(600);
    visible = 'hidden';
    await pass(600);
    visible = 'visible';
    await pass(600);
    expect(removal.told).not.toHaveBeenCalled();
  });

  it('goes when dismissed, and focus moves to the page', async () => {
    const removal = client(untold);
    await show(removal);
    await act(async () => { button('Hide this notice')?.click(); });
    expect(removal.told).toHaveBeenCalledWith(['custom:boat', 'custom:crew'], [], true);
    expect(container.textContent).not.toContain('Boats');
    expect(document.activeElement?.tagName).toBe('H1');
  });

  it('stays, and says so, when dismissing fails', async () => {
    const removal = client(untold);
    removal.told.mockRejectedValue(new Error('locked'));
    await show(removal);
    await act(async () => { button('Hide this notice')?.click(); });
    expect(container.textContent).toContain('Boats');
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('could not be hidden');
  });

  it('shows nothing with empty bins and reports only that the page was in front', async () => {
    const removal = client(empty);
    visible = 'hidden';
    await show(removal);
    await pass(60_000);
    expect(removal.told).not.toHaveBeenCalled();
    await become('visible');
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledWith([], [], false);
    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it('tries again after a failure, and shows a bin that filled meanwhile', async () => {
    const removal = client(empty);
    removal.told.mockRejectedValueOnce(new Error('locked')).mockResolvedValueOnce(untold);
    await show(removal);
    await pass(2_000);
    expect(removal.told).toHaveBeenCalledTimes(1);
    await pass(12_000);
    expect(container.textContent).toContain('Boats');
    await pass(2_000);
    expect(removal.told).toHaveBeenLastCalledWith(['custom:boat', 'custom:crew'], [], false);
  });

  it('shows a label as text only', async () => {
    await show(client({...untold, bins: [{...boats, pluralLabel: '<img src=x onerror=alert(1)>'}]}));
    expect(container.querySelector('img')).toBeNull();
  });
});

describe('the delete question', () => {
  it('says how long the record can be restored', async () => {
    const objects = createFixtureObjectsClient();
    const [record] = (await objects.listRecords('custom:project', {})).records;
    await act(async () => { root.render(<ObjectRecordPage client={objects} apiName="custom:project" recordId={record?.id ?? ''} onNavigate={() => undefined} />); });
    await pass(50);
    await act(async () => { button('Delete')?.click(); });
    const dialog = container.querySelector('[role="alertdialog"]');
    const words = (id: string | null | undefined) => document.getElementById(id ?? '')?.textContent;
    expect(words(dialog?.getAttribute('aria-labelledby'))).toBe(`Delete ${record?.name}?`);
    expect(words(dialog?.getAttribute('aria-describedby'))).toBe('It moves to the recycle bin, where it can be restored for 15 days.');
  });
});

describe('the client', () => {
  const body = {set: true, removes_from: '2027-01-15T09:00:00Z', notice: true, bins: [{object: 'custom:boat', plural_label: 'Boats', records: 9, restorable: true}], files: [{object: 'custom:boat', plural_label: 'Boats', files: 2}]};
  it('reads and reports through the workspace’s routes', async () => {
    const fetcher = vi.fn(async (..._call: Parameters<typeof fetch>) => new Response(JSON.stringify(body)));
    const removal = createRemovalClient('w 1', fetcher as unknown as typeof fetch);
    expect(await removal.status()).toEqual({set: true, removesFrom: '2027-01-15T09:00:00Z', notice: true, bins: [boats], files: [boatFiles]});
    await removal.told(['custom:boat'], ['custom:crew'], true);
    expect(fetcher.mock.calls.map(call => call[0])).toEqual(['/api/v1/workspaces/w%201/recycle-bin', '/api/v1/workspaces/w%201/recycle-bin/told']);
    expect(JSON.parse(String(fetcher.mock.calls[1]?.[1]?.body))).toEqual({bins: ['custom:boat'], files: ['custom:crew'], dismissed: true});
  });
  it('refuses an answer it cannot read, so nothing is reported on it', () => {
    for (const wrong of [null, {}, {...body, bins: 'none'}, {...body, bins: [{object: 1}]}, {...body, bins: [{object: 'custom:boat', plural_label: 'Boats', records: 9}]}, {...body, removes_from: 'soon'}, {...body, files: undefined}, {...body, files: [{object: 'custom:boat', plural_label: 'Boats'}]}]) {
      expect(() => removalFromApi(wrong)).toThrow();
    }
  });
});

describe('in the shell', () => {
  const page = async (mode: string | undefined, route = '/', search = '') => {
    const base = shellFixture('ready');
    const model = {...base, workspaces: base.workspaces.map(item => ({...item, mode}))};
    await act(async () => { root.render(<AppShell model={model} route={route} search={search} onNavigate={to => navigated.push(to)} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={createFixtureObjectsClient()} />); });
    await pass(50);
  };
  it('asks only in a workspace kept on this device', async () => {
    const fetcher = vi.spyOn(globalThis, 'fetch').mockImplementation(async () => new Response(JSON.stringify({set: false, removes_from: untold.removesFrom, notice: true, bins: [{object: 'custom:boat', plural_label: 'Boats', records: 9, restorable: true}], files: []})));
    const asked = () => fetcher.mock.calls.filter(call => String(call[0]).endsWith('/recycle-bin')).length;
    await page('replica');
    await page(undefined);
    expect(asked()).toBe(0);
    await page('local');
    expect(asked()).toBe(1);
    expect(container.textContent).toContain('Deleted records are now removed after a time');
  });
  it('leads an object’s old bin, and its list’s button, to the page with the type chosen', async () => {
    const [first] = (await createFixtureObjectsClient().listObjects()).objects;
    const api = encodeURIComponent(first?.apiName ?? '');
    const onNavigate = vi.fn();
    const at = async (route: string, search: string) => {
      await act(async () => { root.render(<AppShell model={shellFixture('ready')} route={route} search={search} onNavigate={onNavigate} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={createFixtureObjectsClient()} />); });
      await pass(50);
    };
    await at(`/o/${api}`, '?view=recycle-bin');
    expect(onNavigate.mock.calls).toEqual([[`/recycle-bin?type=${api}`, {replace: true}]]);
    onNavigate.mockClear();
    await at(`/o/${api}`, '');
    expect(onNavigate).not.toHaveBeenCalled();
    await act(async () => { button('Recycle bin')?.click(); });
    expect(onNavigate.mock.calls).toEqual([[`/recycle-bin?type=${api}`]]);
    await at('/recycle-bin', `?type=${api}`);
    expect(container.querySelector('h1')?.textContent).toBe('Recycle bin');
    expect(document.title.replace(/[\u2066-\u2069]/g, '')).toBe('Recycle bin - Limiara');
    expect((container.querySelector('.bin-filters select') as HTMLSelectElement | null)?.selectedOptions[0]?.textContent).toBe(first?.label);
  });
});
