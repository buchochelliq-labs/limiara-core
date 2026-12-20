import {describe, expect, it, vi} from 'vitest';
import {createAppearanceClient} from './server';

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

describe('the appearance kept in the workspace (ADR 0047 §8)', () => {
  it('reads the member’s own choice', async () => {
    const fetcher = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) => json({chosen: true, theme: 'platform.themes:tuga', mode: 'dark'}));
    await expect(createAppearanceClient('ws 1', fetcher).load()).resolves.toEqual({theme: 'platform.themes:tuga', mode: 'dark'});
    expect(fetcher.mock.calls[0]?.[0]).toBe('/api/v1/workspaces/ws%201/me/appearance');
  });

  it('gives nothing until the member has chosen', async () => {
    await expect(createAppearanceClient('ws-1', async () => json({chosen: false, theme: null, mode: 'system'})).load()).resolves.toBeNull();
  });

  it('gives nothing when the server has none, fails or answers something else', async () => {
    for (const fetcher of [
      async () => json({code: 'resource.unavailable'}, 404),
      async () => json({code: 'platform.unavailable'}, 503),
      async () => json({chosen: true, theme: 7, mode: 'dark'}),
      async () => json({chosen: true, theme: null, mode: 'neon'}),
      async () => json({chosen: true, theme: 'x'.repeat(301), mode: 'dark'}),
      async () => new Response('<html>', {status: 200}),
      async () => { throw new Error('offline'); },
    ]) await expect(createAppearanceClient('ws-1', fetcher).load()).resolves.toBeNull();
  });

  it('saves a choice, and says when it could not', async () => {
    const fetcher = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) => json({chosen: true, theme: null, mode: 'light'}));
    await expect(createAppearanceClient('ws-1', fetcher).save({theme: null, mode: 'light'})).resolves.toBeUndefined();
    const init = fetcher.mock.calls[0]?.[1];
    expect(init?.method).toBe('PUT');
    expect(JSON.parse(String(init?.body))).toEqual({theme: null, mode: 'light'});
    await expect(createAppearanceClient('ws-1', async () => json({code: 'appearance.invalid'}, 400)).save({theme: null, mode: 'light'})).rejects.toThrow();
    await expect(createAppearanceClient('ws-1', async () => { throw new Error('offline'); }).save({theme: null, mode: 'light'})).rejects.toThrow();
  });
});
