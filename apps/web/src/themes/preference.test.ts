// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {readAppearance, writeAppearance} from './preference';

const scope = {workspaceId: 'ws-1', userId: 'user-1'};

describe('the appearance chosen on this device', () => {
  afterEach(() => { localStorage.clear(); vi.restoreAllMocks(); });

  it('follows the workspace and the device until someone chooses', () => {
    expect(readAppearance(scope)).toEqual({theme: null, mode: 'system'});
  });

  it('keeps a choice per workspace and member', () => {
    writeAppearance(scope, {theme: 'platform.themes:tuga', mode: 'dark'});
    expect(readAppearance(scope)).toEqual({theme: 'platform.themes:tuga', mode: 'dark'});
    expect(readAppearance({...scope, userId: 'user-2'})).toEqual({theme: null, mode: 'system'});
  });

  it('ignores a stored value it does not recognise', () => {
    localStorage.setItem('limiara.appearance.ws-1.user-1', '{"theme": 7, "mode": "neon"}');
    expect(readAppearance(scope)).toEqual({theme: null, mode: 'system'});
    localStorage.setItem('limiara.appearance.ws-1.user-1', 'not json');
    expect(readAppearance(scope)).toEqual({theme: null, mode: 'system'});
  });

  it('still works when storage is unavailable', () => {
    vi.spyOn(localStorage, 'getItem').mockImplementation(() => { throw new Error('blocked'); });
    vi.spyOn(localStorage, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    expect(() => writeAppearance(scope, {theme: null, mode: 'light'})).not.toThrow();
    expect(readAppearance(scope)).toEqual({theme: null, mode: 'system'});
  });
});
