import {describe, expect, it, vi} from 'vitest';
import {MESSAGE_BODY_MAX, messageHost, messagePath, preparedMessageFromApi} from './messageLink';
import {ObjectsApiError} from './api';

describe('opening Messages (ADR 0041 §9)', () => {
  it('opens Messages only in the iPhone app: the shell says whether it can', async () => {
    const original = globalThis.window;
    const shell = (hostname: string) => { (globalThis as {window?: unknown}).window = {location: {protocol: 'https:', hostname}}; };
    const answering = (answer: unknown, ok = true) => vi.fn(async () => ({ok, json: async () => answer}) as Response);
    try {
      // A browser is no phone, and nothing is asked.
      shell('app.example.test');
      const unasked = answering({available: true});
      expect(await messageHost.onPhone(unasked)).toBe(false);
      expect(unasked).not.toHaveBeenCalled();
      // The Android and desktop shells have no such command: an action there only saves.
      shell('limiara.localhost');
      expect(await messageHost.onPhone(answering({available: false}))).toBe(false);
      expect(await messageHost.onPhone(answering({}, false))).toBe(false);
      expect(await messageHost.onPhone(answering('yes'))).toBe(false);
      expect(await messageHost.onPhone(vi.fn(async () => { throw new Error('offline'); }))).toBe(false);
      // The iPhone app says it can.
      const asked = answering({available: true});
      expect(await messageHost.onPhone(asked)).toBe(true);
      expect(asked).toHaveBeenCalledWith(messagePath, expect.objectContaining({headers: {Accept: 'application/json'}}));
    } finally {
      (globalThis as {window?: unknown}).window = original;
    }
  });

  it('hands the shell a number and a text, never a link, and reports whether the phone took it', async () => {
    const sent: unknown[] = [];
    const fetcher = (answer: unknown, ok = true, status = 200) => vi.fn(async (_path: RequestInfo | URL, init?: RequestInit) => { sent.push(JSON.parse(String(init?.body))); return {ok, status, json: async () => answer} as Response; });
    expect(await messageHost.open('+351912345678', 'Hi Maria', fetcher({opened: true}))).toBe('opened');
    expect(sent).toEqual([{to: '+351912345678', body: 'Hi Maria'}]);
    expect(await messageHost.open('+351912345678', '👋'.repeat(MESSAGE_BODY_MAX), fetcher({opened: true}))).toBe('opened');
    sent.length = 1;
    expect(await messageHost.open('+351912345678', 'Hi', fetcher({opened: false}))).toBe('not_opened');
    expect(await messageHost.open('+351912345678', 'Hi', fetcher({code: 'message.invalid'}, false, 400))).toBe('refused');
    // Any other failure is the phone not taking it: the member may try again.
    expect(await messageHost.open('+351912345678', 'Hi', fetcher({code: 'message.unavailable'}, false, 503))).toBe('not_opened');
    expect(await messageHost.open('+351912345678', 'Hi', vi.fn(async () => { throw new Error('offline'); }))).toBe('not_opened');
    // What is no number, or no text, is never sent to the shell.
    const unasked = fetcher({opened: true});
    expect(await messageHost.open('tel:112', 'Hi', unasked)).toBe('refused');
    expect(await messageHost.open('+351912345678', '  ', unasked)).toBe('refused');
    // Nor a text longer than a message is: 300 characters, counted whole.
    expect(await messageHost.open('+351912345678', 'x'.repeat(MESSAGE_BODY_MAX + 1), unasked)).toBe('refused');
    expect(unasked).not.toHaveBeenCalled();
  });

  it('reads only a prepared message of the documented shape; anything else is an error, not "no number"', () => {
    expect(preparedMessageFromApi({status: 'ready', to: '+351912345678', body: 'Hi'})).toEqual({status: 'ready', to: '+351912345678', body: 'Hi'});
    for (const status of ['no_number', 'not_here', 'unprepared'] as const) expect(preparedMessageFromApi({status})).toEqual({status});
    // The limit is 300 characters, counted whole, as the engine and the shell count them.
    const waves = '👋'.repeat(MESSAGE_BODY_MAX);
    expect(preparedMessageFromApi({status: 'ready', to: '+351912345678', body: waves})).toEqual({status: 'ready', to: '+351912345678', body: waves});
    for (const odd of [null, {}, 'no_number', {status: 'sent'}, {status: 'ready'}, {status: 'ready', to: '+351 912', body: 'Hi'}, {status: 'ready', to: '+351912345678&body=x', body: 'Hi'}, {status: 'ready', to: '123456', body: 'Hi'}, {status: 'ready', to: '+351912345678', body: 7}, {status: 'ready', to: '+351912345678', body: ''}, {status: 'ready', to: '+351912345678', body: 'x'.repeat(MESSAGE_BODY_MAX + 1)}]) {
      expect(() => preparedMessageFromApi(odd), JSON.stringify(odd)).toThrow(ObjectsApiError);
    }
  });
});
