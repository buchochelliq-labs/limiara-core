import {describe, expect, it, vi} from 'vitest';
import {createSpeechClient, SpeechError, speechLanguage} from './speech';

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

describe('speech on the phone (ADR 0051 §2)', () => {
  it('asks the recogniser in European Portuguese for Portuguese', () => {
    expect(speechLanguage('pt')).toBe('pt-PT');
    expect(speechLanguage('en')).toBe('en');
    expect(speechLanguage('pt-BR')).toBe('pt-BR');
  });

  it('offers the microphone only where the shell says the language is recognised on the device', async () => {
    const fetcher = vi.fn(async () => json(200, {available: true}));
    expect(await createSpeechClient(fetcher as unknown as typeof fetch).available('pt')).toBe(true);
    expect(fetcher).toHaveBeenCalledWith('/api/device/speech?language=pt-PT', expect.anything());
    // A browser: no shell, so the request fails or answers the web app.
    expect(await createSpeechClient(vi.fn(async () => { throw new TypeError('no shell'); }) as unknown as typeof fetch).available('en')).toBe(false);
    expect(await createSpeechClient(vi.fn(async () => new Response('<html>', {status: 200})) as unknown as typeof fetch).available('en')).toBe(false);
    expect(await createSpeechClient(vi.fn(async () => json(404)) as unknown as typeof fetch).available('en')).toBe(false);
  });

  it('listens once and hands back the text, or null when nothing was heard', async () => {
    const fetcher = vi.fn(async () => json(200, {transcript: 'the boiler pressure is low'}));
    expect(await createSpeechClient(fetcher as unknown as typeof fetch).listen('pt')).toBe('the boiler pressure is low');
    const [path, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect(path).toBe('/api/device/speech');
    expect(init.method).toBe('POST');
    expect(JSON.parse(String(init.body))).toEqual({language: 'pt-PT'});
    expect(await createSpeechClient(vi.fn(async () => json(200, {transcript: null})) as unknown as typeof fetch).listen('en')).toBeNull();
    expect(await createSpeechClient(vi.fn(async () => json(200, {transcript: 7})) as unknown as typeof fetch).listen('en')).toBeNull();
  });

  it('tells each refusal apart by its stable code', async () => {
    const reason = (response: Response | Error) => createSpeechClient(vi.fn(async () => { if (response instanceof Error) throw response; return response; }) as unknown as typeof fetch)
      .listen('en').then(() => 'none', error => (error instanceof SpeechError ? error.reason : 'other'));
    expect(await reason(json(403, {code: 'speech.denied'}))).toBe('denied');
    expect(await reason(json(503, {code: 'speech.unavailable'}))).toBe('unavailable');
    expect(await reason(json(409, {code: 'speech.busy'}))).toBe('busy');
    expect(await reason(json(502, {code: 'speech.failed'}))).toBe('failed');
    expect(await reason(json(400, {code: 'speech.language_invalid'}))).toBe('failed');
    expect(await reason(new TypeError('offline'))).toBe('failed');
  });

  it('stops the listen under way, and never throws for it', async () => {
    const fetcher = vi.fn(async () => new Response(null, {status: 204}));
    await createSpeechClient(fetcher as unknown as typeof fetch).stop();
    expect(fetcher).toHaveBeenCalledWith('/api/device/speech/stop', {method: 'POST'});
    await expect(createSpeechClient(vi.fn(async () => { throw new TypeError('x'); }) as unknown as typeof fetch).stop()).resolves.toBeUndefined();
  });
});
