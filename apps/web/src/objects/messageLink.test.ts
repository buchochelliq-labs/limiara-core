import {describe, expect, it, vi} from 'vitest';
import {MESSAGE_BODY_MAX, messageHost, messagePath, smsHref} from './messageLink';
import {ObjectsApiError} from './api';
import {preparedMessageFromApi} from '../today/api';

describe('the link that opens Messages (ADR 0041 §9)', () => {
  it('is the number and a fully encoded body', () => {
    expect(smsHref('+351912345678', 'Olá Maria, daqui Ada (Tuga). Estou a caminho.')).toBe('sms:+351912345678&body=Ol%C3%A1%20Maria%2C%20daqui%20Ada%20%28Tuga%29.%20Estou%20a%20caminho.');
    expect(smsHref('912345678', 'On my way')).toBe('sms:912345678&body=On%20my%20way');
    // No text: no link. Messages is never opened blank.
    expect(smsHref('+351912345678', '')).toBeNull();
    expect(smsHref('+351912345678', '   ')).toBeNull();
  });

  it('lets nothing in the text add a recipient, a parameter or a scheme', () => {
    const href = smsHref('+351912345678', 'x&body=evil?to=+1999,+1888;tel:112 #frag\n<b>\'(!)*');
    expect(href).toBe('sms:+351912345678&body=x%26body%3Devil%3Fto%3D%2B1999%2C%2B1888%3Btel%3A112%20%23frag%0A%3Cb%3E%27%28%21%29%2A');
    // After the scheme and the number, the only separators are the one `&` and `=` this module wrote.
    const rest = (href ?? '').slice('sms:+351912345678'.length);
    expect(rest.match(/[&=]/g)).toEqual(['&', '=']);
    expect(rest).toMatch(/^&body=[A-Za-z0-9%._~-]*$/);
  });

  it('refuses anything that is not a number', () => {
    for (const to of ['', '+', '12', '123456', '1'.repeat(16), '+351 912 345 678', '+351912345678,+1999', '+351912345678&body=x', '+351912345678?body=x', 'tel:112', '٣٥١٩١٢٣٤٥٦٧٨', '1'.repeat(21), '+35191234567a', '++351912345678']) {
      expect(smsHref(to, 'Hello'), to).toBeNull();
    }
  });

  it('cuts the text to whole characters', () => {
    const href = smsHref('+351912345678', '👋'.repeat(MESSAGE_BODY_MAX + 20)) ?? '';
    expect(decodeURIComponent(href.slice(href.indexOf('body=') + 5))).toBe('👋'.repeat(MESSAGE_BODY_MAX));
    // A lone surrogate cannot be encoded: no link rather than a broken or a blank one.
    expect(smsHref('+351912345678', 'a\ud800')).toBeNull();
  });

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
    const fetcher = (answer: unknown, ok = true) => vi.fn(async (_path: RequestInfo | URL, init?: RequestInit) => { sent.push(JSON.parse(String(init?.body))); return {ok, json: async () => answer} as Response; });
    expect(await messageHost.open('+351912345678', 'Hi Maria', fetcher({opened: true}))).toBe(true);
    expect(sent).toEqual([{to: '+351912345678', body: 'Hi Maria'}]);
    expect(await messageHost.open('+351912345678', 'Hi', fetcher({opened: false}))).toBe(false);
    expect(await messageHost.open('+351912345678', 'Hi', fetcher({code: 'message.invalid'}, false))).toBe(false);
    expect(await messageHost.open('+351912345678', 'Hi', vi.fn(async () => { throw new Error('offline'); }))).toBe(false);
    // What is no number, or no text, is never sent to the shell.
    const unasked = fetcher({opened: true});
    expect(await messageHost.open('tel:112', 'Hi', unasked)).toBe(false);
    expect(await messageHost.open('+351912345678', '  ', unasked)).toBe(false);
    expect(unasked).not.toHaveBeenCalled();
  });

  it('reads only a prepared message of the documented shape; anything else is an error, not "no number"', () => {
    expect(preparedMessageFromApi({status: 'ready', to: '+351912345678', body: 'Hi'})).toEqual({status: 'ready', to: '+351912345678', body: 'Hi'});
    for (const status of ['no_number', 'not_here', 'unprepared'] as const) expect(preparedMessageFromApi({status})).toEqual({status});
    for (const odd of [null, {}, 'no_number', {status: 'sent'}, {status: 'ready'}, {status: 'ready', to: '+351 912', body: 'Hi'}, {status: 'ready', to: '+351912345678&body=x', body: 'Hi'}, {status: 'ready', to: '123456', body: 'Hi'}, {status: 'ready', to: '+351912345678', body: 7}, {status: 'ready', to: '+351912345678', body: ''}, {status: 'ready', to: '+351912345678', body: 'x'.repeat(2001)}]) {
      expect(() => preparedMessageFromApi(odd), JSON.stringify(odd)).toThrow(ObjectsApiError);
    }
  });
});
