// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {directionsTarget} from '../objects/address';
import {createNavigationClient, NAVIGATION_APP_KEY, readNavigationApp, writeNavigationApp} from './navigation';

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), {status, headers: {'content-type': 'application/json'}});
const client = (answer: () => Promise<Response>) => createNavigationClient(answer as unknown as typeof fetch);

afterEach(() => { window.localStorage.clear(); vi.restoreAllMocks(); });

describe('the phone\'s directions apps', () => {
  it('are those the shell names, and none where it opens no directions', async () => {
    expect(await client(async () => json({available: true, apps: ['waze', 'apple', 'elsewhere']})).apps()).toEqual(['apple', 'waze']);
    expect(await client(async () => json({available: false, apps: ['apple']})).apps()).toEqual([]);
    expect(await client(async () => json({}, 404)).apps()).toEqual([]);
    expect(await client(async () => { throw new Error('off'); }).apps()).toEqual([]);
  });

  it('are given where to and nothing else', async () => {
    const fetcher = vi.fn(async () => json({opened: true}));
    const to = {latitude: 38.7, longitude: -9.1, name: 'Ana'};
    expect(await createNavigationClient(fetcher as unknown as typeof fetch).open('google', to)).toBe(true);
    const [path, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect([path, init.method, JSON.parse(String(init.body))]).toEqual(['/api/device/navigation', 'POST', {app: 'google', to: {latitude: 38.7, longitude: -9.1}}]);
    expect(await client(async () => json({opened: false})).open('apple', to)).toBe(false);
    expect(await client(async () => json({}, 503)).open('apple', to)).toBe(false);
  });

  it('remember the member\'s choice on this phone, and only one there is', () => {
    expect(readNavigationApp()).toBeNull();
    expect(writeNavigationApp('waze')).toBe(true);
    expect(readNavigationApp()).toBe('waze');
    window.localStorage.setItem(NAVIGATION_APP_KEY, 'elsewhere');
    expect(readNavigationApp()).toBeNull();
    writeNavigationApp('google');
    writeNavigationApp(null);
    expect(readNavigationApp()).toBeNull();
  });
});

describe('where directions lead', () => {
  it('is the saved coordinates, or the address on one line without its label', () => {
    expect(directionsTarget({line1: 'Rua Nova 1', latitude: 38.7, longitude: -9.1})).toEqual({latitude: 38.7, longitude: -9.1});
    expect(directionsTarget({label: 'Ana Silva', line1: 'Rua Nova 1', locality: 'Lisboa'})).toEqual({address: 'Rua Nova 1, Lisboa'});
    expect(directionsTarget({masked: '***'})).toBeNull();
    expect(directionsTarget({})).toBeNull();
  });

  it('is never longer than the shell opens', () => {
    const to = directionsTarget({line1: 'a'.repeat(190), locality: 'Lisboa'});
    expect(to && 'address' in to ? [...to.address].length : 0).toBeLessThanOrEqual(200);
  });
});
