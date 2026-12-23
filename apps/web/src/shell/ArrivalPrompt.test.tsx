// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {arrivalStartedEvent, type ArrivalClient, type ArrivalPrompt, type ArrivalState} from '../device/arrival';
import {ArrivalContext} from '../device/arrivalContext';
import {LanguageProvider} from '../i18n/LanguageProvider';
import {ObjectsApiError} from '../objects/api';
import {ArrivalPromptWatcher, type RunArrivalAction} from './ArrivalPrompt';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const on: ArrivalState = {available: true, offered: true, enabled: true, radiusM: 150, radiusMinM: 50, radiusMaxM: 500, language: 'en', location: 'always', notifications: true, watched: 1};
const words = {question: 'Are you starting a job here?', accept: 'Start job', decline: 'Not now'};
const boiler = {object: 'p:visit', id: 'vis1', name: 'Boiler service', action: 'start', version: 4};
const radiator = {object: 'p:visit', id: 'vis2', name: 'Radiator repair', action: 'start', version: 7};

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

/** A phone that raises the given questions, one a request, then none. */
function phone(prompts: ArrivalPrompt[], state: ArrivalState = on): ArrivalClient {
  const queue = [...prompts];
  return {
    state: vi.fn(async () => state),
    change: vi.fn(async () => state),
    nextPrompt: vi.fn(async (signal?: AbortSignal) => {
      const next = queue.shift();
      if (next) return next;
      await new Promise<void>(resolve => signal?.addEventListener('abort', () => resolve(), {once: true}));
      return null;
    }),
  };
}

async function show(client: ArrivalClient | null, run: RunArrivalAction) {
  await act(async () => root.render(<LanguageProvider preferred={['en-GB']}>
    <ArrivalContext.Provider value={client}><ArrivalPromptWatcher run={run} retryAfterMs={20} /></ArrivalContext.Provider>
  </LanguageProvider>));
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
}

const dialog = () => document.querySelector('[role="dialog"]');
const buttons = () => Array.from(dialog()?.querySelectorAll('.ui-modal__body button') ?? []) as HTMLButtonElement[];
const press = async (item: HTMLButtonElement | undefined) => {
  if (!item) throw new Error(`no such button: ${dialog()?.textContent}`);
  await act(async () => { item.click(); await new Promise(resolve => setTimeout(resolve, 10)); });
};

describe('the arrival prompt in the app (ADR 0041 §13)', () => {
  it('asks nothing in a browser, where the setting is off, or where the device has none', async () => {
    const run = vi.fn(async () => undefined);
    await show(null, run);
    expect(dialog()).toBeNull();
    const offPhone = phone([{accepted: false, ...words, records: [boiler]}], {...on, enabled: false});
    await show(offPhone, run);
    expect(offPhone.nextPrompt).not.toHaveBeenCalled();
    expect(dialog()).toBeNull();
  });

  it('asks about the one record with two answers, neither chosen, and starts it only on yes', async () => {
    const run = vi.fn(async () => undefined);
    const started = vi.fn();
    window.addEventListener(arrivalStartedEvent, started);
    await show(phone([{accepted: false, ...words, records: [boiler]}]), run);
    expect(dialog()?.textContent).toContain('Are you starting a job here?');
    expect(dialog()?.textContent).toContain('Boiler service');
    expect(buttons().map(item => item.textContent)).toEqual(['Start job', 'Not now']);
    // Both answers look the same, and the question comes before them for focus.
    expect(buttons().every(item => item.className.includes('ui-button--secondary'))).toBe(true);
    expect(dialog()?.querySelector('.ui-modal__body [tabindex="0"]')?.textContent).toBe('Are you starting a job here?');
    // Showing it started nothing.
    expect(run).not.toHaveBeenCalled();
    await press(buttons()[0]);
    expect(run).toHaveBeenCalledWith('p:visit', 'vis1', 'start', 4, {});
    expect(dialog()?.textContent).toContain('Saved.');
    expect(started).toHaveBeenCalledTimes(1);
    window.removeEventListener(arrivalStartedEvent, started);
  });

  it('changes nothing when the member says not now, or closes it', async () => {
    const run = vi.fn(async () => undefined);
    await show(phone([{accepted: false, ...words, records: [boiler]}, {accepted: false, ...words, records: [boiler]}]), run);
    await press(buttons()[1]);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 600)); });
    // The next question; closed with the dialog's own close.
    expect(dialog()).not.toBeNull();
    await press(dialog()?.querySelector('.ui-modal__close') as HTMLButtonElement);
    expect(dialog()).toBeNull();
    expect(run).not.toHaveBeenCalled();
  });

  it('lists the records due at one place, and the member picks one or none', async () => {
    const run = vi.fn(async () => undefined);
    await show(phone([{accepted: false, ...words, records: [boiler, radiator]}]), run);
    expect(Array.from(dialog()?.querySelectorAll('.arrival-prompt__name') ?? []).map(item => item.textContent)).toEqual(['Boiler service', 'Radiator repair']);
    expect(buttons().map(item => (item.getAttribute('aria-label') ?? item.textContent ?? '').replace(/[\u2066-\u2069]/g, ''))).toEqual(['Start job: Boiler service', 'Start job: Radiator repair', 'Not now']);
    await press(buttons()[1]);
    expect(run).toHaveBeenCalledTimes(1);
    expect(run).toHaveBeenCalledWith('p:visit', 'vis2', 'start', 7, {});
  });

  it('runs a yes given on the lock screen for one record, and asks which when there are several', async () => {
    const run = vi.fn(async () => undefined);
    await show(phone([{accepted: true, ...words, records: [boiler]}]), run);
    expect(run).toHaveBeenCalledWith('p:visit', 'vis1', 'start', 4, {});
    expect(dialog()?.textContent).toContain('Boiler service');
    expect(dialog()?.textContent).toContain('Saved.');
    act(() => root.unmount());
    root = createRoot(container);
    const again = vi.fn(async () => undefined);
    await show(phone([{accepted: true, ...words, records: [boiler, radiator]}]), again);
    expect(again).not.toHaveBeenCalled();
    expect(buttons()).toHaveLength(3);
  });

  it('does nothing for a stale question, and shows the usual message when the action refuses', async () => {
    const run = vi.fn(async () => undefined);
    await show(phone([{accepted: true, ...words, records: []}]), run);
    expect(run).not.toHaveBeenCalled();
    expect(dialog()?.textContent).toContain('There is nothing to start here now.');
    act(() => root.unmount());
    root = createRoot(container);
    const refused = vi.fn(async () => { throw new ObjectsApiError('conflict', 'quick_actions.not_offered'); });
    await show(phone([{accepted: false, ...words, records: [boiler]}]), refused);
    await press(buttons()[0]);
    expect(dialog()?.textContent).toContain('That is no longer offered on this record.');
    expect(dialog()?.textContent).not.toContain('Saved.');
    act(() => root.unmount());
    root = createRoot(container);
    const denied = vi.fn(async () => { throw new ObjectsApiError('denied'); });
    await show(phone([{accepted: true, ...words, records: [boiler]}]), denied);
    expect(dialog()?.textContent).toContain('You do not have permission to do that.');
  });

  it('asks the shell again after a state read that failed, and still shows the question', async () => {
    const client = phone([{accepted: false, ...words, records: [boiler]}]);
    const state = vi.fn(async () => on);
    state.mockRejectedValueOnce(new Error('the shell did not answer'));
    client.state = state;
    await show(client, vi.fn(async () => undefined));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 120)); });
    expect(state.mock.calls.length).toBeGreaterThan(1);
    expect(dialog()?.textContent).toContain('Boiler service');
  });

  it('keeps the lock screen in the language the app is in', async () => {
    const client = phone([], {...on, language: 'pt'});
    await show(client, vi.fn(async () => undefined));
    expect(client.change).toHaveBeenCalledWith({language: 'en'});
  });
});
