import {describe, expect, it} from 'vitest';
import {MESSAGE_BODY_MAX, messageHost, smsHref} from './messageLink';
import {preparedMessageFromApi} from '../today/api';

describe('the link that opens Messages (ADR 0041 §9)', () => {
  it('is the number and a fully encoded body', () => {
    expect(smsHref('+351912345678', 'Olá Maria, daqui Ada (Tuga). Estou a caminho.')).toBe('sms:+351912345678&body=Ol%C3%A1%20Maria%2C%20daqui%20Ada%20%28Tuga%29.%20Estou%20a%20caminho.');
    expect(smsHref('912345678', 'On my way')).toBe('sms:912345678&body=On%20my%20way');
    // No text: Messages opens to the number alone.
    expect(smsHref('+351912345678', '')).toBe('sms:+351912345678');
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
    for (const to of ['', '+', '12', '+351 912 345 678', '+351912345678,+1999', '+351912345678&body=x', '+351912345678?body=x', 'tel:112', '٣٥١٩١٢٣٤٥٦٧٨', '1'.repeat(21), '+35191234567a', '++351912345678']) {
      expect(smsHref(to, 'Hello'), to).toBeNull();
    }
  });

  it('cuts the text to whole characters', () => {
    const href = smsHref('+351912345678', '👋'.repeat(MESSAGE_BODY_MAX + 20)) ?? '';
    expect(decodeURIComponent(href.slice(href.indexOf('body=') + 5))).toBe('👋'.repeat(MESSAGE_BODY_MAX));
    // A lone surrogate cannot be encoded: the link carries no text rather than a broken one.
    expect(smsHref('+351912345678', 'a\ud800')).toBe('sms:+351912345678');
  });

  it('opens only sms links', () => {
    const assigned: string[] = [];
    const original = globalThis.window;
    (globalThis as {window?: unknown}).window = {location: {assign: (href: string) => assigned.push(href)}};
    try {
      messageHost.open('https://example.com/');
      messageHost.open('javascript:alert(1)');
      messageHost.open('sms:+351912345678&body=Hi');
    } finally {
      (globalThis as {window?: unknown}).window = original;
    }
    expect(assigned).toEqual(['sms:+351912345678&body=Hi']);
  });

  it('reads only a prepared message of the documented shape', () => {
    expect(preparedMessageFromApi({status: 'ready', to: '+351912345678', body: 'Hi'})).toEqual({status: 'ready', to: '+351912345678', body: 'Hi'});
    expect(preparedMessageFromApi({status: 'no_number'})).toEqual({status: 'no_number'});
    for (const odd of [null, {}, {status: 'ready'}, {status: 'ready', to: '+351 912', body: 'Hi'}, {status: 'ready', to: '+351912345678&body=x', body: 'Hi'}, {status: 'ready', to: '+351912345678', body: 7}, {status: 'ready', to: '+351912345678', body: 'x'.repeat(2001)}]) {
      expect(preparedMessageFromApi(odd)).toEqual({status: 'no_number'});
    }
  });
});
