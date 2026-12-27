// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {ActivityError, activityChangedEvent, activityUnavailable, createActivityClient, elapsedText, progressSince, type ActivityClient, type ActivityOffer, type ActivityState} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {ActivitySettingsPage} from './ActivitySettings';
import {ActivityWatcher} from './ActivityWatcher';
import {appListingObject, type ShellApp} from './apps';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// The plugin's own words, as the shell hands them: nothing in the page names them.
const offer: ActivityOffer = {id: 'example.plugin:in_progress', setting: 'Show the task in progress on the lock screen', label: 'Task in progress', enabled: false, object: 'example.plugin:task', whenField: 'example.plugin:status', whenValues: ['in_progress'], sinceField: 'example.plugin:started_at'};
const off: ActivityState = {available: true, system: 'ready', language: null, activities: [offer], showing: false};

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

/** A phone that keeps the switches it is asked to turn. */
function phone(initial: ActivityState, change?: ActivityClient['change']): ActivityClient {
  let state = initial;
  return {
    state: vi.fn(async () => state),
    change: vi.fn(change ?? (async next => {
      state = {...state, language: next.language ?? state.language, activities: state.activities.map(item => item.id === next.activity ? {...item, enabled: next.enabled ?? item.enabled} : item)};
      return state;
    })),
    nextOpened: vi.fn(async () => null),
  };
}

async function open(client: ActivityClient | null, preferred = ['en-GB']) {
  await act(async () => root.render(<LanguageProvider preferred={preferred}>
    <ActivityContext.Provider value={client}><ActivitySettingsPage onNavigate={() => undefined} /></ActivityContext.Provider>
  </LanguageProvider>));
  await act(async () => { await Promise.resolve(); });
}

/** The page's text without the marks that isolate what is put into a sentence. */
const said = () => (container.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const status = () => container.querySelector('.activity-settings__state')?.textContent;
/** Waits for the catalogue of another language to load. */
async function until(done: () => boolean) {
  for (let tries = 0; tries < 100 && !done(); tries += 1) {
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
  }
}
const button = (name: string) => Array.from(container.querySelectorAll('button')).find(item => item.textContent?.trim() === name);
const press = async (name: string) => {
  const found = button(name);
  if (!found) throw new Error(`no button ${name}: ${container.textContent}`);
  await act(async () => { found.click(); await Promise.resolve(); await Promise.resolve(); });
};

describe('Settings → Lock screen (ADR 0054 §7)', () => {
  it('says so where the device cannot show it, and offers no switch', async () => {
    await open(null);
    expect(container.textContent).toContain('This device cannot show what is in progress on its lock screen.');
    expect(button('Turn on')).toBeUndefined();
    await open(phone(activityUnavailable));
    expect(container.textContent).toContain('This device cannot show what is in progress on its lock screen.');
    // A device that only lists what the workspace declares still offers no switch.
    await open(phone({...activityUnavailable, activities: [offer]}));
    expect(button('Turn on')).toBeUndefined();
  });

  it('says so when the workspace declares nothing', async () => {
    await open(phone({...off, activities: []}));
    expect(container.textContent).toContain('Nothing in this workspace can be shown on the lock screen.');
    expect(button('Turn on')).toBeUndefined();
  });

  it('is off until the member turns it on, and says exactly what the lock screen shows', async () => {
    const client = phone(off);
    const changed = vi.fn();
    window.addEventListener(activityChangedEvent, changed);
    await open(client);
    expect(container.querySelector('h2')?.textContent).toBe('Show the task in progress on the lock screen');
    expect(status()).toBe('Off');
    expect(said()).toContain('The lock screen shows "Task in progress" and the time since it started.');
    expect(container.textContent).toContain('no name, no address and nothing from the record');
    expect(container.textContent).toContain('Nobody else can turn it on for you.');
    expect(container.textContent).toContain('after eight hours');
    expect(client.change).not.toHaveBeenCalled();
    // The button names what it turns on, for a screen reader.
    expect(button('Turn on')?.getAttribute('aria-label')).toBe('Turn on: Show the task in progress on the lock screen');
    await press('Turn on');
    expect(client.change).toHaveBeenCalledWith({activity: 'example.plugin:in_progress', enabled: true, language: 'en'});
    expect(status()).toBe('On');
    expect(changed).toHaveBeenCalledTimes(1);
    await press('Turn off');
    expect(client.change).toHaveBeenLastCalledWith({activity: 'example.plugin:in_progress', enabled: false, language: 'en'});
    expect(status()).toBe('Off');
    window.removeEventListener(activityChangedEvent, changed);
  });

  it('says everything one switch shows, the state before first', async () => {
    await open(phone({...off, activities: [{...offer, earlier: {label: 'Task picked up', whenValues: ['picked_up'], sinceField: 'example.plugin:picked_up_at'}}]}));
    expect(container.querySelectorAll('li')).toHaveLength(1);
    expect(Array.from(container.querySelectorAll('li p')).slice(1).map(line => line.textContent?.replace(/[\u2068\u2069]/g, ''))).toEqual([
      'The lock screen shows "Task picked up" and the time since you set off.',
      'The lock screen shows "Task in progress" and the time since it started.',
    ]);
  });

  it('says that the arrival time is shown too, where it is', async () => {
    await open(phone({...off, activities: [{...offer, earlier: {label: 'Task picked up', whenValues: ['picked_up'], sinceField: 'example.plugin:picked_up_at', arrival: true}}]}));
    expect(container.querySelectorAll('li p')[1]?.textContent).toContain('since you set off. Once you have asked for the route, it also shows about when you arrive.');
  });

  it('says why when the phone has Live Activities off for the app, and stays off', async () => {
    const client = phone({...off, system: 'off_in_system'}, async () => { throw new ActivityError('off_in_system'); });
    await open(client);
    // Said before any press: the member need not be refused to find out.
    expect(container.textContent).toContain('The phone does not allow it');
    await press('Turn on');
    expect(container.textContent).toContain('The phone does not allow it');
    expect(container.textContent).toContain('Live Activities are turned off for this app.');
    expect(status()).toBe('Off');
    // Already on, then turned off in the phone's settings: said without a press.
    await open(phone({...off, system: 'off_in_system', activities: [{...offer, enabled: true}]}));
    expect(container.textContent).toContain('Live Activities are turned off for this app.');
  });

  it('says a read failed, never that the device cannot, and reads again when asked', async () => {
    const client = phone(off);
    vi.mocked(client.state).mockRejectedValueOnce(new ActivityError('failed'));
    await open(client);
    expect(container.textContent).toContain('Not loaded');
    expect(container.textContent).toContain('The setting could not be read. Try again in a moment.');
    expect(container.textContent).not.toContain('This device cannot show');
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
    await press('Try again');
    expect(container.textContent).not.toContain('Not loaded');
    expect(status()).toBe('Off');
    expect(button('Turn on')).toBeDefined();
  });

  // ADR 0054 §10: every state of the page on a phone 390 points wide. The
  // test DOM has no layout, so what is checked here is that each state
  // says what it is, keeps one heading, and names every control; that
  // nothing is wider than the screen is measured in a real browser when
  // the screenshots are taken.
  it('says what it is in every state on a phone 390 points wide', async () => {
    const width = Object.getOwnPropertyDescriptor(window, 'innerWidth');
    Object.defineProperty(window, 'innerWidth', {configurable: true, value: 390});
    const media = vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: query.includes('48rem'), media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as MediaQueryList);
    try {
      const failing = phone(off);
      vi.mocked(failing.state).mockRejectedValue(new ActivityError('failed'));
      const states: Array<[string, ActivityClient | null, string, string | undefined]> = [
        ['off', phone(off), 'Off', 'Turn on'],
        ['on', phone({...off, showing: true, activities: [{...offer, enabled: true}]}), 'On', 'Turn off'],
        ['off in iOS', phone({...off, system: 'off_in_system'}), 'The phone does not allow it', 'Turn on'],
        // An Android phone, an iPad, a desktop and an iOS too old all answer this.
        ['not available', phone(activityUnavailable), 'This device cannot show what is in progress on its lock screen. It works in the iPhone app, on iOS 16.1 or later.', undefined],
        ['no native half', null, 'This device cannot show what is in progress on its lock screen.', undefined],
        ['nothing declared', phone({...off, activities: []}), 'Nothing in this workspace can be shown on the lock screen.', undefined],
        ['not read', failing, 'The setting could not be read. Try again in a moment.', 'Try again'],
      ];
      for (const [name, client, words, control] of states) {
        act(() => root.unmount());
        root = createRoot(container);
        await open(client);
        expect(said(), name).toContain(words);
        expect(container.querySelectorAll('h1'), name).toHaveLength(1);
        const buttons = Array.from(container.querySelectorAll('button'));
        expect(buttons.map(item => item.textContent?.trim()), name).toEqual(control ? [control] : []);
        for (const item of buttons) expect((item.getAttribute('aria-label') ?? item.textContent ?? '').trim(), name).not.toBe('');
        // Every sentence is whole: no key shows through, and no text is cut by the page.
        expect(said(), name).not.toMatch(/settings\.lock_screen\./);
      }
    } finally {
      media.mockRestore();
      if (width) Object.defineProperty(window, 'innerWidth', width);
    }
  });

  it('says so when the change could not be saved', async () => {
    await open(phone(off, async () => { throw new ActivityError('failed'); }));
    expect(container.textContent).not.toContain('The phone does not allow it');
    await press('Turn on');
    expect(container.textContent).toContain('Not saved');
    expect(container.textContent).toContain('That could not be saved. Try again in a moment.');
    expect(status()).toBe('Off');
  });

  it('is written whole in Portuguese, around the plugin’s own words', async () => {
    const client = phone(off);
    await open(client, ['pt-PT']);
    await until(() => container.querySelector('h1')?.textContent === 'Ecrã bloqueado');
    expect(client.state).toHaveBeenCalledWith('pt-PT', expect.anything());
    expect(container.querySelector('h1')?.textContent).toBe('Ecrã bloqueado');
    expect(said()).toContain('O ecrã bloqueado mostra “Task in progress” e o tempo decorrido desde o início.');
    expect(container.textContent).toContain('Ninguém a pode ativar por si.');
    await press('Ativar');
    expect(client.change).toHaveBeenCalledWith({activity: 'example.plugin:in_progress', enabled: true, language: 'pt-PT'});
    expect(status()).toBe('Ativado');
  });
});

describe('the lock screen activity’s client', () => {
  const json = (status: number, body: unknown) => new Response(status === 204 ? null : JSON.stringify(body), {status, headers: {'Content-Type': 'application/json'}});

  it('reads the state in the page’s language and keeps only what it knows', async () => {
    const fetcher = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(200, {available: true, system: 'ready', language: 'en', showing: true, record: 'tsk1', activities: [
      {id: 'p:a', setting: 'S', label: 'L', enabled: true, object: 'p:o', when_field: 'p:s', when_values: ['x', 7], since_field: 'p:t', record: 'tsk1'},
      {id: 'p:b', label: 'no object'},
    ]}));
    const state = await createActivityClient(fetcher as unknown as typeof fetch).state('pt-PT');
    expect(fetcher.mock.calls[0]?.[0]).toBe('/api/device/activity?language=pt-PT');
    expect(state).toEqual({available: true, system: 'ready', language: 'en', showing: true, activities: [{id: 'p:a', setting: 'S', label: 'L', enabled: true, object: 'p:o', whenField: 'p:s', whenValues: ['x'], sinceField: 'p:t'}]});
  });

  it('reads the state before, and leaves out one it cannot read', async () => {
    const entry = {id: 'p:a', setting: 'S', label: 'L', enabled: true, object: 'p:o', when_field: 'p:s', when_values: ['x'], since_field: 'p:t'};
    const read = async (earlier: unknown) => (await createActivityClient((async () => json(200, {available: true, system: 'ready', activities: [{...entry, earlier}]})) as unknown as typeof fetch).state()).activities[0]?.earlier;
    expect(await read({label: 'B', when_values: ['w', 7], since_field: 'p:u', record: 'tsk1'})).toEqual({label: 'B', whenValues: ['w'], sinceField: 'p:u'});
    expect(await read({label: 'B', when_values: ['w'], since_field: 'p:u', arrival: true})).toMatchObject({arrival: true});
    for (const none of [null, undefined, 'B', {label: 'B', when_values: ['w']}]) expect(await read(none)).toBeUndefined();
  });

  it('tells a read that failed from a device without it', async () => {
    // Failed: a refusal, a dropped connection, an answer that is not JSON.
    await expect(createActivityClient((async () => json(500, {})) as unknown as typeof fetch).state()).rejects.toMatchObject({reason: 'failed'});
    await expect(createActivityClient((async () => { throw new Error('offline'); }) as unknown as typeof fetch).state()).rejects.toMatchObject({reason: 'failed'});
    await expect(createActivityClient((async () => new Response('<html>', {status: 200})) as unknown as typeof fetch).state()).rejects.toMatchObject({reason: 'failed'});
    // Not here: the shell says so, or has no such route.
    expect(await createActivityClient((async () => json(200, {available: false})) as unknown as typeof fetch).state()).toEqual(activityUnavailable);
    expect(await createActivityClient((async () => json(404, {})) as unknown as typeof fetch).state()).toEqual(activityUnavailable);
  });

  it('sends a change as the shell reads it, and names each refusal', async () => {
    const fetcher = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(200, {available: true, system: 'ready', activities: []}));
    await createActivityClient(fetcher as unknown as typeof fetch).change({activity: 'p:a', enabled: true, language: 'en'});
    expect(fetcher.mock.calls[0]).toEqual(['/api/device/activity', expect.objectContaining({method: 'PUT', body: '{"activity":"p:a","enabled":true,"language":"en"}'})]);
    for (const [code, reason] of [['activity.off_in_system', 'off_in_system'], ['activity.unavailable', 'unavailable'], ['activity.not_saved', 'failed']] as const) {
      const refused = createActivityClient((async () => json(403, {code})) as unknown as typeof fetch).change({activity: 'p:a', enabled: true});
      await expect(refused).rejects.toMatchObject({reason});
    }
  });

  it('waits for a tap and answers the object to open', async () => {
    expect(await createActivityClient((async () => json(204, null)) as unknown as typeof fetch).nextOpened()).toBeNull();
    expect(await createActivityClient((async () => json(200, {object: 'p:o', record: 'tsk1'})) as unknown as typeof fetch).nextOpened()).toBe('p:o');
    await expect(createActivityClient((async () => json(503, {})) as unknown as typeof fetch).nextOpened()).rejects.toMatchObject({reason: 'unavailable'});
  });
});

describe('what counts as in progress, and for how long', () => {
  const now = Date.parse('2026-05-04T10:00:00Z');

  it('is the start field while the state field holds one of the declared values', () => {
    expect(progressSince(offer, {'example.plugin:status': 'in_progress', 'example.plugin:started_at': '2026-05-04T09:30:00Z'}, now)).toBe(Date.parse('2026-05-04T09:30:00Z'));
    expect(progressSince(offer, {'example.plugin:status': 'done', 'example.plugin:started_at': '2026-05-04T09:30:00Z'}, now)).toBeUndefined();
  });

  it('is nothing without a start that can be read', () => {
    for (const started of [undefined, null, '', 'yesterday', 12]) {
      expect(progressSince(offer, {'example.plugin:status': 'in_progress', 'example.plugin:started_at': started}, now)).toBeUndefined();
    }
  });

  it('counts a start in the future as now, as the lock screen does', () => {
    expect(progressSince(offer, {'example.plugin:status': 'in_progress', 'example.plugin:started_at': '2026-05-04T16:00:00Z'}, now)).toBe(now);
  });

  it('is written as the lock screen counts it', () => {
    expect(elapsedText(0)).toBe('0:00');
    expect(elapsedText(-5000)).toBe('0:00');
    expect(elapsedText(65_000)).toBe('1:05');
    expect(elapsedText(59 * 60_000 + 59_999)).toBe('59:59');
    expect(elapsedText(3_600_000)).toBe('1:00:00');
    expect(elapsedText(26 * 3_600_000 + 61_000)).toBe('26:01:01');
  });
});

describe('a tap on what the lock screen shows (ADR 0054 §2)', () => {
  const app = (id: string, objects: string[]): ShellApp => ({id, label: id, icon: 'apps', items: objects.map(object => ({id: `${id}-${object}`, kind: 'object', label: object, route: `/o/${object}`, object}))});

  it('opens the app that lists the object: the current one first', () => {
    const [first, second, third] = [app('first', ['a']), app('second', ['b']), app('third', ['a', 'b'])];
    expect(appListingObject([first, second, third], second, 'a')?.id).toBe('first');
    expect(appListingObject([first, second, third], third, 'a')?.id).toBe('third');
    expect(appListingObject([first, second, third], undefined, 'b')?.id).toBe('second');
    expect(appListingObject([first, second], first, 'c')).toBeUndefined();
  });

  async function watch(client: ActivityClient | null, onOpen: (object: string) => void, preferred = ['en-GB']) {
    await act(async () => root.render(<LanguageProvider preferred={preferred}>
      <ActivityContext.Provider value={client}><ActivityWatcher onOpen={onOpen} retryAfterMs={20} /></ActivityContext.Provider>
    </LanguageProvider>));
    for (let turn = 0; turn < 10; turn += 1) await act(async () => { await Promise.resolve(); });
  }

  it('tells the page the object, once, and keeps the lock screen in the app’s language', async () => {
    const taps: Array<string | null> = ['example.plugin:task'];
    const client = phone({...off, language: 'en', activities: [{...offer, enabled: true}]});
    client.nextOpened = vi.fn((signal?: AbortSignal) => {
      const next = taps.shift();
      if (next !== undefined) return Promise.resolve(next);
      // Then waits, as the shell's long poll does, until the page goes away.
      return new Promise<string | null>(resolve => signal?.addEventListener('abort', () => resolve(null)));
    });
    const opened = vi.fn();
    await watch(client, opened, ['pt-PT']);
    await until(() => vi.mocked(client.change).mock.calls.some(([change]) => change.language === 'pt-PT'));
    expect(client.change).toHaveBeenCalledWith({language: 'pt-PT'});
    expect(opened).toHaveBeenCalledTimes(1);
    expect(opened).toHaveBeenCalledWith('example.plugin:task');
  });

  it('reads again after a read that failed, and still hears the tap', async () => {
    const client = phone({...off, language: 'en', activities: [{...offer, enabled: true}]});
    vi.mocked(client.state).mockRejectedValueOnce(new ActivityError('failed'));
    const taps: Array<string | null> = ['example.plugin:task'];
    client.nextOpened = vi.fn((signal?: AbortSignal) => {
      const next = taps.shift();
      if (next !== undefined) return Promise.resolve(next);
      return new Promise<string | null>(resolve => signal?.addEventListener('abort', () => resolve(null)));
    });
    const opened = vi.fn();
    await watch(client, opened);
    await until(() => opened.mock.calls.length > 0);
    expect(vi.mocked(client.state).mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(opened).toHaveBeenCalledWith('example.plugin:task');
  });

  it('asks nothing more while everything is off, until the member changes it', async () => {
    vi.useFakeTimers();
    try {
      const allOff = phone(off);
      await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
        <ActivityContext.Provider value={allOff}><ActivityWatcher onOpen={() => undefined} retryAfterMs={20} /></ActivityContext.Provider>
      </LanguageProvider>));
      await act(async () => { await vi.advanceTimersByTimeAsync(10); });
      expect(allOff.state).toHaveBeenCalledTimes(1);
      // Ten minutes with nothing on: the shell is not asked again.
      await act(async () => { await vi.advanceTimersByTimeAsync(10 * 60_000); });
      expect(allOff.state).toHaveBeenCalledTimes(1);
      expect(allOff.nextOpened).not.toHaveBeenCalled();
      await act(async () => { window.dispatchEvent(new Event(activityChangedEvent)); await vi.advanceTimersByTimeAsync(10); });
      expect(allOff.state).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('asks nothing of a device without it, or while everything is off', async () => {
    const opened = vi.fn();
    await watch(null, opened);
    const unavailable = phone(activityUnavailable);
    await watch(unavailable, opened);
    expect(unavailable.nextOpened).not.toHaveBeenCalled();
    const allOff = phone(off);
    await watch(allOff, opened);
    expect(allOff.nextOpened).not.toHaveBeenCalled();
    expect(allOff.change).not.toHaveBeenCalled();
    expect(opened).not.toHaveBeenCalled();
  });
});
