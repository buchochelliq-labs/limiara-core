// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {directionsTarget} from '../objects/address';
import {createNavigationClient, NAVIGATION_APP_KEY, readNavigationApp, writeNavigationApp} from './navigation';

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), {status, headers: {'content-type': 'application/json'}});
const client = (answer: () => Promise<Response>) => createNavigationClient(answer as unknown as typeof fetch);

afterEach(() => { window.localStorage.clear(); vi.restoreAllMocks(); });

describe('the phone\'s directions apps', () => {
  it('are those the shell names, and none where it opens no directions', async () => {
    const apps = [{id: 'pathfinder', name: 'Pathfinder'}, {id: 'waze', name: 'Waze'}];
    expect(await client(async () => json({available: true, apps: [...apps, 'apple', {id: 'no name'}, {id: 'x', name: ' '}]})).apps()).toEqual(apps);
    expect(await client(async () => json({available: false, apps})).apps()).toEqual([]);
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

  it('remember the member\'s choice on this phone, by its id', () => {
    expect(readNavigationApp()).toBeNull();
    expect(writeNavigationApp('waze')).toBe(true);
    expect(readNavigationApp()).toBe('waze');
    window.localStorage.setItem(NAVIGATION_APP_KEY, 'Not an id');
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

  it('is never longer than the shell opens, and never loses the street, the town or the country', () => {
    const line = (address: Record<string, string>) => {
      const to = directionsTarget(address);
      const text = to && 'address' in to ? to.address : '';
      expect([...text].length).toBeLessThanOrEqual(200);
      return text;
    };
    const whole = {building: 'Edif\u00edcio Atl\u00e2ntico', line1: 'Rua Nova 1', floor: '3', unit: 'Esq', line2: 'Zona Industrial', locality: 'Porto', postcode: '4000-001', region: 'Norte', country: 'PT'};
    expect(line(whole)).toBe('Edif\u00edcio Atl\u00e2ntico, Rua Nova 1, 3 Esq, Zona Industrial, Porto, Norte, 4000-001, PT');
    // What helps least to find the street goes first, a whole part at a time.
    expect(line({...whole, building: 'B'.repeat(100), line2: 'L'.repeat(60)})).toBe(`Rua Nova 1, 3 Esq, ${'L'.repeat(60)}, Porto, Norte, 4000-001, PT`);
    expect(line({...whole, line2: 'L'.repeat(200)})).toBe('Rua Nova 1, Porto, Norte, 4000-001, PT');
    expect(line({...whole, line1: 'R'.repeat(200), region: 'N'.repeat(100)})).toMatch(/^R{100,}, Porto, 4000-001, PT$/);
    expect(line({line1: '\u{1F3E0}'.repeat(200), locality: 'Porto'})).toMatch(/, Porto$/);
  });
});
