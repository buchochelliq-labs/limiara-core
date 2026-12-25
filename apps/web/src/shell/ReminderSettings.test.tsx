// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createReminderClient, ReminderError, remindersChangedEvent, remindersUnavailable, type ReminderClient, type ReminderOffer, type ReminderState} from '../device/reminders';
import {RemindersContext} from '../device/remindersContext';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {ReminderSettingsPage} from './ReminderSettings';
import {ReminderWatcher} from './ReminderWatcher';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// The plugin's own words, as the shell hands them: nothing in the page names them.
const offer: ReminderOffer = {id: 'example.plugin:next_task', setting: 'Remind me before my next task', text: 'Your next task is due in 30 minutes', enabled: false};
const off: ReminderState = {available: true, system: 'ready', language: null, leadMinutes: 30, leadOptions: [10, 15, 30, 45, 60], reminders: [offer]};
const on: ReminderState = {...off, reminders: [{...offer, enabled: true}]};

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

/** A phone that keeps what it is asked to change. */
function phone(initial: ReminderState, change?: ReminderClient['change']): ReminderClient {
  let state = initial;
  return {
    state: vi.fn(async () => state),
    change: vi.fn(change ?? (async next => {
      state = {...state, system: next.enabled ? 'ready' : state.system, language: next.language ?? state.language, leadMinutes: next.leadMinutes ?? state.leadMinutes, reminders: state.reminders.map(item => item.id === next.reminder ? {...item, enabled: next.enabled ?? item.enabled} : item)};
      return state;
    })),
    nextOpened: vi.fn(async () => null),
  };
}

async function open(client: ReminderClient | null, preferred = ['en-GB']) {
  await act(async () => root.render(<LanguageProvider preferred={preferred}>
    <RemindersContext.Provider value={client}><ReminderSettingsPage onNavigate={() => undefined} /></RemindersContext.Provider>
  </LanguageProvider>));
  await act(async () => { await Promise.resolve(); });
}

/** The page's text without the marks that isolate what is put into a sentence. */
const said = () => (container.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const status = () => container.querySelector('.reminder-settings__state')?.textContent;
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

describe('Settings → Reminders (ADR 0054 §7)', () => {
  it('is off until the member turns it on, and says exactly what the notice says', async () => {
    const client = phone(off);
    const changed = vi.fn();
    window.addEventListener(remindersChangedEvent, changed);
    await open(client);
    expect(container.querySelector('h2')?.textContent).toBe('Remind me before my next task');
    expect(status()).toBe('Off');
    expect(said()).toContain('The notification says "Your next task is due in 30 minutes"');
    expect(said()).toContain('no name, no address and nothing from the record');
    expect(said()).toContain('Nobody else can turn it on for you.');
    // How long before is asked only once something is on.
    expect(container.querySelector('select')).toBeNull();
    expect(button('Turn on')?.getAttribute('aria-label')).toBe('Turn on: Remind me before my next task');
    // The phone already lets the app notify: nothing to explain.
    await press('Turn on');
    expect(client.change).toHaveBeenCalledWith({reminder: 'example.plugin:next_task', enabled: true, language: 'en'});
    expect(status()).toBe('On');
    expect(changed).toHaveBeenCalledTimes(1);
    await press('Turn off');
    expect(client.change).toHaveBeenLastCalledWith({reminder: 'example.plugin:next_task', enabled: false, language: 'en'});
    expect(status()).toBe('Off');
    window.removeEventListener(remindersChangedEvent, changed);
  });

  it('explains before the phone asks its own question, and asks nothing when cancelled', async () => {
    const client = phone({...off, system: 'not_asked'});
    await open(client);
    await press('Turn on');
    expect(said()).toContain('the phone asks whether you allow it');
    expect(client.change).not.toHaveBeenCalled();
    await press('Cancel');
    expect(client.change).not.toHaveBeenCalled();
    expect(status()).toBe('Off');
    await press('Turn on');
    await press('Continue');
    expect(client.change).toHaveBeenCalledTimes(1);
    expect(status()).toBe('On');
  });

  it('says when one is on and the phone was never asked, and asks through the explanation', async () => {
    const client = phone({...on, system: 'not_asked'});
    await open(client);
    // On, but nothing can be shown: the page never says only "On".
    expect(status()).toBe('On');
    const warning = container.querySelector('.ui-alert');
    expect(warning?.textContent).toContain('Nothing is shown yet');
    expect(warning?.textContent).toContain('This phone has not asked you yet whether the app may notify you.');
    await press('Allow notifications');
    expect(said()).toContain('the phone asks whether you allow it');
    expect(client.change).not.toHaveBeenCalled();
    await press('Cancel');
    expect(client.change).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(button('Turn off'));
    // It can still be turned off without the phone asking anything.
    expect(button('Turn off')).toBeDefined();
    await press('Allow notifications');
    await press('Continue');
    expect(client.change).toHaveBeenCalledWith({reminder: 'example.plugin:next_task', enabled: true, language: 'en'});
    expect(said()).not.toContain('Nothing is shown yet');
    // The warning went with its action: focus is on the switch.
    expect(document.activeElement).toBe(button('Turn off'));
    // Off, there is nothing to warn of.
    act(() => root.unmount());
    root = createRoot(container);
    await open(phone({...off, system: 'not_asked'}));
    expect(button('Allow notifications')).toBeUndefined();
  });

  it('moves focus to the explanation, and back to the switch when it closes', async () => {
    const client = phone({...off, system: 'not_asked'});
    await open(client);
    const heading = () => container.querySelector('.reminder-settings__explain h3');
    await press('Turn on');
    expect(heading()?.getAttribute('tabindex')).toBe('-1');
    expect(document.activeElement).toBe(heading());
    await press('Cancel');
    expect(document.activeElement).toBe(button('Turn on'));
    // The member says no to the phone.
    vi.mocked(client.change).mockRejectedValueOnce(new ReminderError('off_in_system'));
    await press('Turn on');
    await press('Continue');
    expect(document.activeElement).toBe(button('Turn on'));
  });

  it('lets the member pick how long before, 30 minutes until they do', async () => {
    const client = phone(on);
    await open(client);
    const select = container.querySelector('select');
    expect(select?.value).toBe('30');
    expect(Array.from(select?.options ?? []).map(option => option.textContent)).toEqual(['10 minutes', '15 minutes', '30 minutes', '45 minutes', '60 minutes']);
    // The field has a label of its own.
    expect(container.querySelector(`label[for="${select?.id}"]`)?.textContent).toContain('How long before');
    await act(async () => {
      if (!select) throw new Error('no select');
      select.value = '45';
      select.dispatchEvent(new Event('change', {bubbles: true}));
      await Promise.resolve();
    });
    expect(client.change).toHaveBeenCalledWith({leadMinutes: 45, language: 'en'});
    expect(container.querySelector('select')?.value).toBe('45');
  });

  it('says why when notifications are off for the app, before a press and after a refusal', async () => {
    await open(phone({...on, system: 'off_in_system'}));
    expect(said()).toContain('Notifications are turned off for this app.');
    act(() => root.unmount());
    root = createRoot(container);
    // The member answers no to the phone's question.
    await open(phone({...off, system: 'not_asked'}, async () => { throw new ReminderError('off_in_system'); }));
    expect(said()).not.toContain('Notifications are turned off for this app.');
    await press('Turn on');
    await press('Continue');
    expect(said()).toContain('Notifications are turned off for this app.');
    expect(button('Continue')).toBeUndefined();
    expect(status()).toBe('Off');
  });

  it('remembers a refusal when another one is turned on', async () => {
    const other: ReminderOffer = {...offer, id: 'example.plugin:next_call', setting: 'Remind me before my next call'};
    const client = phone({...on, system: 'not_asked', reminders: [{...offer, enabled: true}, other]}, async () => { throw new ReminderError('off_in_system'); });
    await open(client);
    await press('Allow notifications');
    await press('Continue');
    expect(said()).toContain('Notifications are turned off for this app.');
    await press('Turn on');
    // The phone was asked: nothing says it never was, or explains its question again.
    expect(said()).not.toContain('Nothing is shown yet');
    expect(button('Continue')).toBeUndefined();
    expect(said()).toContain('Notifications are turned off for this app.');
  });

  it('reads what the phone allows again when the member comes back to the app', async () => {
    const client = phone({...off, system: 'off_in_system'});
    await open(client);
    vi.mocked(client.state).mockResolvedValue(off);
    await act(async () => { document.dispatchEvent(new Event('visibilitychange')); await Promise.resolve(); });
    expect(said()).not.toContain('Notifications are turned off for this app.');
  });

  it('says a read or a change failed, never that the device cannot', async () => {
    const client = phone(off, async () => { throw new ReminderError('failed'); });
    vi.mocked(client.state).mockRejectedValueOnce(new ReminderError('failed'));
    await open(client);
    expect(said()).toContain('The setting could not be read. Try again in a moment.');
    expect(said()).not.toContain('This device cannot remind you');
    await press('Try again');
    await press('Turn on');
    expect(said()).toContain('That could not be saved. Try again in a moment.');
    expect(status()).toBe('Off');
  });

  it('offers no switch where there is nothing to turn on', async () => {
    for (const [client, words] of [
      [null, 'This device cannot remind you. It works in the iPhone app.'],
      [phone(remindersUnavailable), 'This device cannot remind you. It works in the iPhone app.'],
      [phone({...off, reminders: []}), 'Nothing in this workspace can remind you.'],
    ] as const) {
      act(() => root.unmount());
      root = createRoot(container);
      await open(client);
      expect(said()).toContain(words);
      expect(container.querySelectorAll('button')).toHaveLength(0);
    }
  });

  it('is written whole in Portuguese, around the plugin’s own words', async () => {
    const client = phone(on);
    await open(client, ['pt-PT']);
    await until(() => container.querySelector('h1')?.textContent === 'Lembretes');
    expect(client.state).toHaveBeenCalledWith('pt-PT', expect.anything());
    expect(said()).toContain('A notificação diz “Your next task is due in 30 minutes”');
    expect(container.querySelector('option')?.textContent).toBe('10 minutos');
    expect(said()).not.toMatch(/settings\.reminders\./);
  });
});

describe('the reminders’ client', () => {
  const json = (status: number, body: unknown) => new Response(status === 204 ? null : JSON.stringify(body), {status, headers: {'Content-Type': 'application/json'}});
  const answering = (status: number, body: unknown) => createReminderClient((async () => json(status, body)) as unknown as typeof fetch);

  it('reads the state in the page’s language and keeps only what it knows', async () => {
    const fetcher = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(200, {available: true, system: 'not_asked', language: 'en', lead_minutes: 45, lead_options: [10, 'x', 45], reminders: [
      {id: 'p:a', setting: 'S', text: 'T', enabled: true, record: 'tsk1'},
      {id: 'p:b'},
    ]}));
    expect(await createReminderClient(fetcher as unknown as typeof fetch).state('pt-PT')).toEqual({available: true, system: 'not_asked', language: 'en', leadMinutes: 45, leadOptions: [10, 45], reminders: [{id: 'p:a', setting: 'S', text: 'T', enabled: true}]});
    expect(fetcher.mock.calls[0]?.[0]).toBe('/api/device/reminders?language=pt-PT');
  });

  it('tells a read that failed from a device without it', async () => {
    await expect(answering(500, {}).state()).rejects.toMatchObject({reason: 'failed'});
    await expect(createReminderClient((async () => { throw new Error('offline'); }) as unknown as typeof fetch).state()).rejects.toMatchObject({reason: 'failed'});
    expect(await answering(404, {}).state()).toEqual(remindersUnavailable);
    expect((await answering(200, {available: false}).state()).available).toBe(false);
  });

  it('sends a change as the shell reads it, and names each refusal', async () => {
    const fetcher = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => json(200, {available: true}));
    await createReminderClient(fetcher as unknown as typeof fetch).change({reminder: 'p:a', enabled: true, leadMinutes: 15, language: 'en'});
    expect(fetcher.mock.calls[0]).toEqual(['/api/device/reminders', expect.objectContaining({method: 'PUT', body: '{"reminder":"p:a","enabled":true,"lead_minutes":15,"language":"en"}'})]);
    for (const [code, reason] of [['reminders.off_in_system', 'off_in_system'], ['reminders.unavailable', 'unavailable'], ['reminders.changed', 'failed']] as const) {
      await expect(answering(403, {code}).change({})).rejects.toMatchObject({reason});
    }
  });

  it('waits for a tap and answers the object to open', async () => {
    expect(await answering(204, null).nextOpened()).toBeNull();
    expect(await answering(200, {object: 'p:o'}).nextOpened()).toBe('p:o');
    await expect(answering(503, {}).nextOpened()).rejects.toMatchObject({reason: 'unavailable'});
  });
});

describe('a tap on a reminder (ADR 0054 §6)', () => {
  it('tells the page the object once, only while one is on', async () => {
    const taps: Array<string | null> = ['example.plugin:task'];
    const client = phone({...off, language: 'en'});
    client.nextOpened = vi.fn((signal?: AbortSignal) => {
      const next = taps.shift();
      if (next !== undefined) return Promise.resolve(next);
      return new Promise<string | null>(resolve => signal?.addEventListener('abort', () => resolve(null)));
    });
    const opened = vi.fn();
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
      <RemindersContext.Provider value={client}><ReminderWatcher onOpen={opened} retryAfterMs={20} /></RemindersContext.Provider>
    </LanguageProvider>));
    for (let turn = 0; turn < 10; turn += 1) await act(async () => { await Promise.resolve(); });
    expect(client.nextOpened).not.toHaveBeenCalled();
    await client.change({reminder: offer.id, enabled: true});
    await act(async () => { window.dispatchEvent(new Event(remindersChangedEvent)); });
    await until(() => opened.mock.calls.length > 0);
    expect(opened).toHaveBeenCalledTimes(1);
    expect(opened).toHaveBeenCalledWith('example.plugin:task');
  });

  it('pauses after an empty answer that came at once, and still hears the next tap soon', async () => {
    let tap: string | null = null;
    const client = phone({...on, language: 'en'});
    client.nextOpened = vi.fn(() => new Promise<string | null>(resolve => setTimeout(() => { resolve(tap); tap = null; }, 1)));
    const opened = vi.fn();
    await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
      <RemindersContext.Provider value={client}><ReminderWatcher onOpen={opened} /></RemindersContext.Provider>
    </LanguageProvider>));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 300)); });
    expect(vi.mocked(client.nextOpened).mock.calls.length).toBeGreaterThan(0);
    expect(vi.mocked(client.nextOpened).mock.calls.length).toBeLessThanOrEqual(2);
    tap = 'example.plugin:task';
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 700)); });
    expect(opened).toHaveBeenCalledTimes(1);
  });
});
