import {describe, expect, it, vi} from 'vitest';
import {ORIGINAL} from './original';
import {createNativeChrome, nativeAppearance} from './native';

describe('the native chrome (ADR 0047 §7)', () => {
  it('sends the mode and the canvas and primary colours by day and at night, as #rrggbb', () => {
    expect(nativeAppearance(ORIGINAL, 'dark')).toEqual({
      mode: 'dark',
      light: {canvas: '#ffffff', primary: '#0b4f3a'},
      dark: {canvas: '#0b1612', primary: '#f8e3b8'},
    });
  });

  it('writes colours in lower case', () => {
    const theme = {...ORIGINAL, light: {...ORIGINAL.light, canvas: '#FFFFFF', primary: '#0B4F3A'}};
    expect(nativeAppearance(theme, 'system').light).toEqual({canvas: '#ffffff', primary: '#0b4f3a'});
  });

  it('puts the appearance to the device once for each change', async () => {
    const fetcher = vi.fn(async () => new Response(null, {status: 204}));
    const send = createNativeChrome(fetcher);
    send(ORIGINAL, 'dark');
    send(ORIGINAL, 'dark');
    send(ORIGINAL, 'light');
    await Promise.resolve();
    expect(fetcher).toHaveBeenCalledTimes(2);
    expect(fetcher).toHaveBeenNthCalledWith(1, '/api/device/appearance', expect.objectContaining({method: 'PUT', body: JSON.stringify(nativeAppearance(ORIGINAL, 'dark'))}));
    expect(fetcher).toHaveBeenNthCalledWith(2, '/api/device/appearance', expect.objectContaining({method: 'PUT', body: JSON.stringify(nativeAppearance(ORIGINAL, 'light'))}));
  });

  it('tries again after a send that failed', async () => {
    const fetcher = vi.fn(async () => { throw new Error('offline'); });
    const send = createNativeChrome(fetcher);
    send(ORIGINAL, 'dark');
    await new Promise(resolve => setTimeout(resolve, 0));
    send(ORIGINAL, 'dark');
    expect(fetcher).toHaveBeenCalledTimes(2);
  });
});
