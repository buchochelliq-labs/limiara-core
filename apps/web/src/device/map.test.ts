import {describe, expect, it, vi} from 'vitest';
import {createDeviceMapClient, MAX_MAP_PINS, type MapPin} from './map';

const json = (value: unknown, status = 200) => new Response(JSON.stringify(value), {status, headers: {'content-type': 'application/json'}});
const pin = (record: string): MapPin => ({record, look: 'other', detail: '10:30'});

const lookup = {approximate: 'approximate position', retry: true};

describe('the phone\'s map client', () => {
  it('sends which records to draw, never a name or a place, and reads the answer', async () => {
    const fetcher = vi.fn(async () => json({map: 3, change: 1, placed: ['a', 7], unplaced: ['b'], approximate: ['a'], missing: {b: 'not_found', c: 'elsewhere', d: 39.13}, position: 'denied', read: 2, picture_missing: true, tapped: 'a'}));
    const client = createDeviceMapClient(fetcher as unknown as typeof fetch);
    expect(await client.show('p', 'o', 'address', [pin('a')], lookup)).toEqual({map: 3, change: 1, read: 2, unread: null, placed: ['a'], unplaced: ['b'], approximate: ['a'], missing: {b: 'not_found'}, position: 'denied', pictureMissing: true, tapped: 'a'});
    const [path, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect([path, init.method]).toEqual(['/api/device/map', 'POST']);
    expect(JSON.parse(String(init.body))).toEqual({page: 'p', object: 'o', address: 'address', pins: [{record: 'a', look: 'other', detail: '10:30'}], approximate: 'approximate position', retry: true});
  });

  it('says why it is not known which records have a pin', async () => {
    const told = async (unread: unknown) => (await createDeviceMapClient((async () => json({map: 1, change: 2, unread, placed: []})) as unknown as typeof fetch).next(1, 1))?.unread;
    expect([await told('locked'), await told('loading'), await told('unheard'), await told(undefined)]).toEqual(['locked', 'loading', 'failed', null]);
  });

  it('sends no more records than the shell draws', async () => {
    const fetcher = vi.fn(async () => json({map: 1, change: 1, placed: []}));
    await createDeviceMapClient(fetcher as unknown as typeof fetch).show('p', 'o', 'a', Array.from({length: MAX_MAP_PINS + 1}, (_, index) => pin(String(index))), lookup);
    const [, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect((JSON.parse(String(init.body)) as {pins: unknown[]}).pins).toHaveLength(MAX_MAP_PINS);
  });

  it('says there is no map whenever the shell does not say there is one', async () => {
    expect(await createDeviceMapClient((async () => json({available: false})) as unknown as typeof fetch).available()).toBe(false);
    // No answer is not a no.
    for (const answer of [async () => json({}, 503), async () => new Response('x'), async () => { throw new Error('off'); }]) {
      expect(await createDeviceMapClient(answer as unknown as typeof fetch).available()).toBeNull();
    }
    expect(await createDeviceMapClient((async () => json({available: true})) as unknown as typeof fetch).available()).toBe(true);
  });

  it('reads and keeps the member’s yes in the shell', async () => {
    const allowed = (body: unknown, status = 200) => createDeviceMapClient((async () => json(body, status)) as unknown as typeof fetch).ways();
    expect(await allowed({available: true, ways_allowed: true, company: 'Mapmakers'})).toEqual({allowed: true, company: 'Mapmakers'});
    expect(await allowed({available: true, company: 'Mapmakers'})).toEqual({allowed: false, company: 'Mapmakers'});
    // Without a map, an answer, or who it is sent to, there is nothing to allow.
    expect(await allowed({available: true, ways_allowed: true})).toBeNull();
    expect(await allowed({available: false, ways_allowed: true, company: 'Mapmakers'})).toBeNull();
    await expect(allowed({}, 503)).rejects.toThrow('failed');
    const fetcher = vi.fn(async (_path: string, _init: RequestInit) => new Response(null, {status: 204}));
    await createDeviceMapClient(fetcher as unknown as typeof fetch).allowWays(false);
    const [path, init] = fetcher.mock.calls[0]!;
    expect([path, init.method, JSON.parse(String(init.body))]).toEqual(['/api/device/map/ways', 'PUT', {allowed: false}]);
    await expect(createDeviceMapClient((async () => json({code: 'device.map_not_saved'}, 500)) as unknown as typeof fetch).allowWays(true)).rejects.toMatchObject({reason: 'failed'});
  });

  it('reads about when the member arrives as the shell holds it', async () => {
    const fetcher = vi.fn(async () => json({arrival: {arrives_at: 1_800_000_840}}));
    expect(await createDeviceMapClient(fetcher as unknown as typeof fetch).arrival('a/b')).toBe(1_800_000_840_000);
    expect((fetcher.mock.calls[0] as unknown as [string])[0]).toBe('/api/device/map/route?record=a%2Fb');
    expect(await createDeviceMapClient((async () => json({arrival: null})) as unknown as typeof fetch).arrival('a')).toBeNull();
    await expect(createDeviceMapClient((async () => json({}, 503)) as unknown as typeof fetch).arrival('a')).rejects.toMatchObject({reason: 'failed'});
  });

  it('asks for the way to a record by its id alone, and reads how long and how far', async () => {
    const fetcher = vi.fn(async () => json({outcome: 'found', seconds: 840, metres: 5230, arrives_at: 1_800_000_840, latitude: 38.7}));
    const client = createDeviceMapClient(fetcher as unknown as typeof fetch);
    expect(await client.route(3, 'a')).toEqual({outcome: 'found', seconds: 840, metres: 5230, arrivesAt: 1_800_000_840_000});
    const [path, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect([path, init.method, JSON.parse(String(init.body))]).toEqual(['/api/device/map/route', 'POST', {map: 3, record: 'a'}]);
  });

  it('says why there is no way, and takes no number for one that is none', async () => {
    const route = (body: unknown, status = 200) => createDeviceMapClient((async () => json(body, status)) as unknown as typeof fetch).route(1, 'a');
    for (const outcome of ['denied', 'off', 'imprecise', 'not_found', 'failed', 'later']) expect(await route({outcome, seconds: null, metres: null})).toEqual({outcome});
    expect(await route({outcome: 'found', seconds: -1, metres: 3})).toEqual({outcome: 'failed'});
    expect(await route({outcome: 'found', seconds: 108_000, metres: 3})).toEqual({outcome: 'found', seconds: 108_000, metres: 3});
    expect(await route({outcome: 'teleported'})).toEqual({outcome: 'failed'});
    expect(await route({code: 'device.map_lookup_off'}, 409)).toEqual({outcome: 'lookup_off'});
    expect(await route({code: 'device.map_no_pin'}, 409)).toEqual({outcome: 'no_pin'});
    expect(await route({code: 'device.map_too_many_routes'}, 429)).toEqual({outcome: 'too_many'});
    expect(await route({code: 'device.map_ways_not_allowed'}, 409)).toEqual({outcome: 'not_allowed'});
    await expect(route({code: 'device.map_gone'}, 410)).rejects.toMatchObject({reason: 'gone'});
  });

  it('tells why a request came to nothing, and nothing new from a failure', async () => {
    const refusing = (code: string, status: number) => createDeviceMapClient((async () => json({code}, status)) as unknown as typeof fetch);
    await expect(refusing('device.map_gone', 410).next(1, 1)).rejects.toMatchObject({reason: 'gone'});
    await expect(refusing('device.map_unavailable', 503).show('p', 'o', 'a', [], lookup)).rejects.toMatchObject({reason: 'failed'});
    expect(await createDeviceMapClient((async () => new Response(null, {status: 204})) as unknown as typeof fetch).next(1, 1)).toBeNull();
  });

  it('is told whether the member is shown, and refuses any other answer', async () => {
    expect(await createDeviceMapClient((async () => json({position: 'denied'})) as unknown as typeof fetch).position(1, true)).toBe('denied');
    await expect(createDeviceMapClient((async () => json({position: {latitude: 1}})) as unknown as typeof fetch).position(1, true)).rejects.toMatchObject({reason: 'failed'});
  });
});
