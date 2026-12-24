// @vitest-environment happy-dom
import {act} from 'react';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';

// The app never unmounts itself; here each test ends its own.
const roots = vi.hoisted(() => [] as {unmount(): void}[]);
vi.mock('react-dom/client', async original => {
  const actual = await original<typeof import('react-dom/client')>();
  return {...actual, createRoot: (...given: Parameters<typeof actual.createRoot>) => { const root = actual.createRoot(...given); roots.push(root); return root; }};
});

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const other = '018f0000-0000-7000-8000-000000000002';
const workspaces = [{id: '018f0000-0000-7000-8000-000000000001', name: 'Tuga'}, {id: other, name: 'Outra'}];
const features = {navigation: [{id: 'reports', label: 'Reports', route: '/reports', icon: 'reports', order: 1}], permissions: [], revision: 'one', apps: [], guided_creates: []};
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

/** What the host answers for the workspace's features now: a refusal, or a failure to answer. */
let answer: {status: number; body: unknown} | 'unreachable';
let asked = 0;
let visible: 'visible' | 'hidden';

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
  answer = {status: 200, body: features};
  asked = 0;
  visible = 'visible';
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visible);
  window.history.replaceState({}, '', '/');
  document.body.innerHTML = '<div id="root"></div>';
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const path = new URL(String(input), 'https://limiara.test').pathname;
    if (path === '/api/v1/workspaces') return json(200, {data: workspaces});
    if (path === '/api/v1/me') return json(200, {user: {id: 'u1', display_name: 'Ada'}});
    if (path.endsWith('/ui/contributions')) {
      asked += 1;
      if (answer === 'unreachable') throw new TypeError('no answer');
      return json(answer.status, answer.body);
    }
    return json(404, {status: 404});
  }));
});
afterEach(() => {
  act(() => { for (const root of roots.splice(0)) root.unmount(); });
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
async function start() {
  await act(async () => { await import('./main'); });
  await pass(50);
}
const refresh = async () => { await act(async () => { window.dispatchEvent(new Event('focus')); }); await pass(1); };
const returns = async () => { visible = 'visible'; await act(async () => { document.dispatchEvent(new Event('visibilitychange')); }); await pass(1); };
const page = () => document.querySelector('main h1');
const cover = () => document.querySelector<HTMLDialogElement>('dialog.files-locked');
const failed = () => document.body.textContent?.includes('Feature navigation is unavailable') ?? false;
const locked = {status: 409, body: {code: 'storage.workspace_locked', status: 409}};
const slow = {timeout: 30_000};

describe('the workspace\'s features, read again', slow, () => {
  it.each([['a server error', {status: 503, body: {code: 'store.unavailable'}}], ['no answer', 'unreachable']] as const)('keeps the page through %s, and gives up in the end', async (_name, refusal) => {
    await start();
    const before = page();
    expect(before).not.toBeNull();
    answer = refusal;
    await refresh();
    expect(page()).toBe(before);
    expect(cover()).toBeNull();
    answer = {status: 200, body: features};
    await pass(2_000);
    expect(page()).toBe(before);
    answer = refusal;
    await refresh();
    await pass(40_000);
    expect(page()).toBe(before);
    // Asking more often does not make it wait longer.
    await refresh();
    await pass(30_000);
    expect(failed()).toBe(true);
  });

  it('covers the page while the phone\'s files are locked, and shows the same page after', async () => {
    await start();
    const before = page();
    answer = locked;
    await refresh();
    expect(page()).toBe(before);
    expect(cover()?.open).toBe(true);
    answer = {status: 200, body: features};
    await pass(1_100);
    expect(page()).toBe(before);
    expect(cover()).toBeNull();
  });

  it('does not count the time the app was away', async () => {
    await start();
    const before = page();
    answer = locked;
    visible = 'hidden';
    await pass(10 * 60_000);
    expect(page()).toBe(before);
    expect(cover()?.open).toBe(true);
    await returns();
    expect(page()).toBe(before);
    answer = {status: 200, body: features};
    await pass(1_100);
    expect(page()).toBe(before);
    expect(cover()).toBeNull();
  });

  it.each([[401, 'auth.required'], [403, 'permission.denied'], [404, 'workspace.not_found'], [409, 'sync.lease_expired']])('takes the page away at once at %i %s, also while covered', async (status, code) => {
    await start();
    const before = page();
    answer = locked;
    await refresh();
    answer = {status, body: {code, status}};
    await refresh();
    expect(before?.isConnected).toBe(false);
    expect(cover()).toBeNull();
  });

  it('takes a change of access at once', async () => {
    await start();
    const before = page();
    answer = {status: 200, body: {...features, revision: 'two'}};
    await refresh();
    expect(before?.isConnected).toBe(false);
    expect(page()).not.toBeNull();
  });

  it('says a first load failed while the files are locked, and opens once they are not', async () => {
    answer = locked;
    await start();
    expect(failed()).toBe(true);
    answer = {status: 200, body: features};
    await returns();
    expect(page()).not.toBeNull();
    expect(failed()).toBe(false);
    expect(asked).toBe(2);
  });

  it('opens another workspace at once, whatever the last one was waiting for', async () => {
    await start();
    const before = page();
    answer = {status: 503, body: {}};
    await refresh();
    const select = Array.from(document.querySelectorAll('select')).find(item => item.querySelector(`option[value="${other}"]`));
    expect(select).toBeDefined();
    await act(async () => { select!.value = other; select!.dispatchEvent(new Event('change', {bubbles: true})); });
    await pass(1);
    expect(before?.isConnected).toBe(false);
  });
});
