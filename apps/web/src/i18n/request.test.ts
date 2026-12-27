import {afterEach, describe, expect, it, vi} from 'vitest';
import {languageFetch, setRequestLanguage} from './request';

afterEach(() => { vi.unstubAllGlobals(); setRequestLanguage('en'); });

describe('languageFetch', () => {
  it('asks for the shell\'s language and keeps the request\'s own headers', async () => {
    const sent = vi.fn(async () => new Response('{}'));
    vi.stubGlobal('fetch', sent);
    await languageFetch('/api/v1/me');
    setRequestLanguage('pt-PT');
    await languageFetch('/api/v1/me', {method: 'POST', headers: {'content-type': 'application/json'}});
    await languageFetch('/api/v1/me', {headers: {'accept-language': 'en'}});
    const headers = sent.mock.calls.map(call => (call as unknown as [string, RequestInit])[1].headers as Headers);
    expect(headers.map(value => value.get('accept-language'))).toEqual(['en', 'pt-PT', 'en']);
    expect(headers[1].get('content-type')).toBe('application/json');
    expect((sent.mock.calls[1] as unknown as [string, RequestInit])[1].method).toBe('POST');
  });
});
