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

/** What the host answers for the workspace's features now: a refusal, or a failure to answer, at once or never. */
let answer: {status: number; body: unknown} | 'unreachable' | 'silent' | 'web page' | {after: number; status?: number} | Promise<never>;
let asked = 0;
/** The language they were last asked in. */
let askedIn: string | null = null;
/** What the member and their workspaces answer instead, and how often they were asked for. */
let context: {status: number} | 'unreachable' | undefined;
let contextAsked = 0;
let visible: 'visible' | 'hidden';

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
  answer = {status: 200, body: features};
  asked = 0;
  context = undefined;
  contextAsked = 0;
  visible = 'visible';
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visible);
  window.history.replaceState({}, '', '/');
  document.body.innerHTML = '<div id="root"></div>';
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = new URL(String(input), 'https://limiara.test').pathname;
    if (path === '/api/v1/workspaces') contextAsked += 1;
    if (context && (path === '/api/v1/workspaces' || path === '/api/v1/me')) {
      if (context === 'unreachable') throw new TypeError('no answer');
      return json(context.status, {});
    }
    if (path === '/api/v1/workspaces') return json(200, {data: workspaces});
    if (path === '/api/v1/me') return json(200, {user: {id: 'u1', display_name: 'Ada'}});
    if (path.endsWith('/ui/contributions')) {
      asked += 1;
      askedIn = new Headers(init?.headers).get('accept-language');
      if (answer instanceof Promise) return answer;
      if (answer === 'unreachable') throw new TypeError('no answer');
      if (answer === 'silent') return new Promise<Response>(() => undefined);
      if (typeof answer === 'object' && 'after' in answer) { const {after, status = 200} = answer; return new Promise<Response>(resolve => { setTimeout(() => resolve(json(status, status === 200 ? features : {})), after); }); }
      if (answer === 'web page') return new Response('<!doctype html><p>Sign in to the network</p>', {status: 200, headers: {'content-type': 'text/html'}});
      return json(answer.status, answer.body);
    }
    return json(404, {status: 404});
  }));
});
afterEach(() => {
  act(() => { for (const root of roots.splice(0)) root.unmount(); });
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  document.body.innerHTML = '';
});

const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
async function start() {
  await act(async () => { await import('./main'); });
  await pass(50);
}
const refresh = async () => { await act(async () => { window.dispatchEvent(new Event('focus')); }); await pass(1); };
const leaves = async () => { visible = 'hidden'; await act(async () => { document.dispatchEvent(new Event('visibilitychange')); }); };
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

  it('reads them again when the member chooses another language', async () => {
    window.history.replaceState({}, '', '/settings/language');
    localStorage.clear();
    await start();
    expect([asked, askedIn]).toEqual([1, 'en']);
    const select = document.querySelector<HTMLSelectElement>('main select');
    if (!select) throw new Error('no language list');
    await act(async () => { select.value = 'pt-PT'; select.dispatchEvent(new Event('change', {bubbles: true})); });
    await act(async () => { await vi.dynamicImportSettled(); });
    await pass(50);
    expect([asked, askedIn]).toEqual([2, 'pt-PT']);
    localStorage.clear();
  });

  it('takes a change of access at once', async () => {
    await start();
    const before = page();
    answer = {status: 200, body: {...features, revision: 'two'}};
    await refresh();
    expect(before?.isConnected).toBe(false);
    expect(page()).not.toBeNull();
  });

  describe('when the member and their workspaces cannot be read at first', () => {
    // Development stands fixtures in for them.
    beforeEach(() => { vi.stubEnv('DEV', false); });
    const shown = () => document.body.textContent?.includes('Reports') ?? false;

    it.each([['a server error', {status: 503}], ['no answer', 'unreachable']] as const)('tries again by itself after %s, and when the app comes back', async (_name, refusal) => {
      context = refusal;
      await start();
      expect(shown()).toBe(false);
      expect(contextAsked).toBe(1);
      await pass(15_000);
      expect(contextAsked).toBe(2);
      await leaves();
      context = undefined;
      await returns();
      await pass(50);
      expect(contextAsked).toBe(3);
      expect(shown()).toBe(true);
      await pass(60_000);
      expect(contextAsked).toBe(3);
    });

    it.each([[401], [403]])('does not try again after %i', async status => {
      context = {status};
      await start();
      await leaves();
      await returns();
      await pass(60_000);
      expect(contextAsked).toBe(1);
    });
  });

  it.each(['a switch of workspace', 'signing out'])('forgets the actions sent without an answer at %s', async how => {
    await start();
    const {unansweredOf} = await import('./today/unanswered');
    const {waysOf} = await import('./today/ways');
    waysOf(workspaces[0]!.id, 'u1').set('left', {to: 'null', leftAt: 1});
    unansweredOf(workspaces[0]!.id, 'u1').set('sent', 4);
    if (how === 'signing out') {
      vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(() => undefined);
      await act(async () => { document.querySelector<HTMLButtonElement>('.user-menu > button')?.click(); });
      const button = Array.from(document.querySelectorAll('button')).find(item => item.textContent?.includes('Sign out'));
      expect(button).toBeDefined();
      await act(async () => { button!.click(); });
    } else {
      const select = Array.from(document.querySelectorAll('select')).find(item => item.querySelector(`option[value="${other}"]`));
      await act(async () => { select!.value = other; select!.dispatchEvent(new Event('change', {bubbles: true})); });
    }
    expect(unansweredOf(workspaces[0]!.id, 'u1').size).toBe(0);
    expect(waysOf(workspaces[0]!.id, 'u1').size).toBe(0);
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

  it('gives up on a read that is never answered, and reads again', async () => {
    await start();
    const before = page();
    answer = 'silent';
    await refresh();
    expect(asked).toBe(2);
    await pass(28_000);
    expect(asked).toBe(2);
    await pass(4_000);
    expect(page()).toBe(before);
    expect(asked).toBeGreaterThan(2);
    answer = {status: 200, body: features};
    // Coming back asks anew, whatever is still out.
    await returns();
    await pass(12_000);
    expect(page()).toBe(before);
    answer = 'silent';
    await refresh();
    await pass(75_000);
    expect(failed()).toBe(true);
  });

  it('works on a network that takes 25 seconds for every answer, and still opens another workspace', async () => {
    answer = {after: 25_000};
    await start();
    await pass(25_000);
    const before = page();
    expect(document.body.textContent).toContain('Reports');
    await pass(5 * 60_000);
    expect(page()).toBe(before);
    expect(failed()).toBe(false);
    const select = Array.from(document.querySelectorAll('select')).find(item => item.querySelector(`option[value="${other}"]`));
    await act(async () => { select!.value = other; select!.dispatchEvent(new Event('change', {bubbles: true})); });
    await pass(20_000);
    expect(failed()).toBe(false);
    await pass(6_000);
    expect(document.body.textContent).toContain('Reports');
  });

  it('says that a first load failed when 30 seconds bring no answer', async () => {
    answer = 'silent';
    await start();
    await pass(29_000);
    expect(failed()).toBe(false);
    await pass(1_500);
    expect(failed()).toBe(true);
  });

  describe.each([['the first load', false], ['a switch of workspace', true]])('leaving and coming back during %s', (_name, switching) => {
    async function loading(next: typeof answer) {
      if (!switching) answer = next;
      await start();
      if (switching) {
        answer = next;
        const select = Array.from(document.querySelectorAll('select')).find(item => item.querySelector(`option[value="${other}"]`));
        await act(async () => { select!.value = other; select!.dispatchEvent(new Event('change', {bubbles: true})); });
      }
      await pass(1_000);
      await leaves();
      await pass(1_000);
      await returns();
    }
    const shown = () => document.body.textContent?.includes('Reports') ?? false;

    it('opens on a good answer', async () => {
      await loading({after: 5_000});
      expect(shown()).toBe(false);
      await pass(5_000);
      expect(shown()).toBe(true);
      expect(asked).toBe(switching ? 2 : 1);
    });

    it('says that it failed, and opens later', async () => {
      await loading({after: 5_000, status: 503});
      answer = {status: 200, body: features};
      await pass(5_000);
      expect(failed()).toBe(true);
      await pass(15_000);
      expect(shown()).toBe(true);
    });

    it('says that it failed without an answer', async () => {
      await loading('silent');
      await pass(31_000);
      expect(failed()).toBe(true);
    });
  });

  it('does not keep the pages longer for a member who comes and goes while nothing answers', async () => {
    await start();
    answer = 'silent';
    await refresh();
    for (let index = 0; index < 15; index += 1) {
      await pass(5_000);
      await leaves();
      await pass(1_000);
      await returns();
    }
    expect(failed()).toBe(true);
  });

  it('counts a read without an answer from 10 seconds on', async () => {
    await start();
    const before = page();
    answer = 'silent';
    await refresh();
    await pass(69_000);
    expect(page()).toBe(before);
    await pass(1_500);
    expect(failed()).toBe(true);
  });

  it('ends the hold on time while a read is still out', async () => {
    await start();
    const before = page();
    answer = locked;
    await refresh();
    answer = 'silent';
    await pass(59_000);
    expect(page()).toBe(before);
    expect(cover()?.open).toBe(true);
    await pass(1_500);
    expect(before?.isConnected).toBe(false);
    expect(cover()).toBeNull();
    expect(failed()).toBe(true);
  });

  it('goes on counting where it stopped when the app comes back, so that leaving it buys no time', async () => {
    await start();
    const before = page();
    answer = {status: 503, body: {}};
    await refresh();
    await pass(40_000);
    await leaves();
    await pass(5 * 60_000);
    expect(page()).toBe(before);
    await returns();
    await pass(15_000);
    expect(page()).toBe(before);
    await pass(8_000);
    expect(failed()).toBe(true);
  });

  it('takes a page of the network\'s own, answered as a success, for no answer that may pass', async () => {
    await start();
    answer = 'web page';
    await refresh();
    expect(failed()).toBe(true);
  });

  it.each([[{}], [[]], [null], ['ok'], [{navigation: {}, permissions: [], revision: 'one'}]])('takes a success of another shape, %j, for a refusal that will not pass', async body => {
    await start();
    answer = {status: 200, body};
    await refresh();
    expect(failed()).toBe(true);
  });

  it('asks nothing more once it has left, also when a read fails after', async () => {
    await start();
    let fail: (reason: unknown) => void = () => undefined;
    answer = new Promise<never>((_resolve, reject) => { fail = reject; });
    await refresh();
    const before = asked;
    act(() => { for (const root of roots.splice(0)) root.unmount(); });
    answer = 'unreachable';
    await act(async () => { fail(new TypeError('no answer')); });
    expect(vi.getTimerCount()).toBe(0);
    await pass(60_000);
    expect(asked).toBe(before);
  });

  it('lets no key reach the page behind the cover, and every key after', async () => {
    await start();
    const heard: string[] = [];
    const listen = (event: Event) => { heard.push(`${event.type} ${(event as KeyboardEvent).key}`); };
    const types = ['keydown', 'keypress', 'keyup'];
    // As a drag does: at the window, before anything else hears it.
    for (const type of types) { document.addEventListener(type, listen); window.addEventListener(type, listen, true); }
    const press = (key: string) => {
      const down = new KeyboardEvent('keydown', {key, bubbles: true, cancelable: true});
      act(() => {
        const at = cover() ?? document.body;
        at.dispatchEvent(down);
        for (const type of types.slice(1)) at.dispatchEvent(new KeyboardEvent(type, {key, bubbles: true}));
      });
      return down;
    };
    answer = locked;
    await refresh();
    expect(press('Escape').defaultPrevented).toBe(true);
    // The browser's own keys still work.
    expect(press('r').defaultPrevented).toBe(false);
    expect(heard).toEqual([]);
    expect(cover()?.open).toBe(true);
    answer = {status: 200, body: features};
    await pass(1_100);
    press('Escape');
    expect(heard).toHaveLength(6);
    for (const type of types) { document.removeEventListener(type, listen); window.removeEventListener(type, listen, true); }
  });

  it('gives focus back to where it was when the cover goes', async () => {
    // As browsers do: focus goes into the dialog, and back when it closes, if it is still in the page.
    const {close, showModal} = HTMLDialogElement.prototype;
    let was: Element | null = null;
    const opened = vi.spyOn(HTMLDialogElement.prototype, 'showModal').mockImplementation(function (this: HTMLDialogElement) {
      was = document.activeElement;
      showModal.call(this);
      this.tabIndex = -1;
      this.focus();
    });
    vi.spyOn(HTMLDialogElement.prototype, 'close').mockImplementation(function (this: HTMLDialogElement) {
      if (this.isConnected) (was as HTMLElement | null)?.focus();
      close.call(this);
    });
    await start();
    const link = document.querySelector<HTMLElement>('main a, main button, a[href]');
    link?.focus();
    expect(document.activeElement).toBe(link);
    answer = locked;
    await refresh();
    expect(document.activeElement).toBe(cover());
    answer = {status: 200, body: features};
    await pass(1_100);
    expect(cover()).toBeNull();
    expect(document.activeElement).toBe(link);
    expect(opened).toHaveBeenCalledTimes(1);
  });
});
