import {describe, expect, it, vi} from 'vitest';
import {ArrivalError, arrivalUnavailable, createArrivalClient} from './arrival';

const json = (status: number, body?: unknown) => new Response(body === undefined ? null : JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});
const client = (fetcher: unknown) => createArrivalClient(fetcher as typeof fetch);

describe('the arrival prompt on the phone (ADR 0041 §13)', () => {
  it('is not available in a browser, or on a device without the native half', async () => {
    expect(await client(vi.fn(async () => { throw new TypeError('no shell'); })).state()).toEqual(arrivalUnavailable);
    expect(await client(vi.fn(async () => new Response('<html>', {status: 200}))).state()).toEqual(arrivalUnavailable);
    expect(await client(vi.fn(async () => json(200, {available: false}))).state()).toEqual(arrivalUnavailable);
    expect(arrivalUnavailable.enabled).toBe(false);
  });

  it('reads the setting and what the phone allows', async () => {
    const state = await client(vi.fn(async () => json(200, {available: true, offered: true, enabled: true, radius_m: 200, radius_min_m: 50, radius_max_m: 500, language: 'pt', location: 'when_in_use', notifications: false, watched: 3}))).state();
    expect(state).toEqual({available: true, offered: true, enabled: true, radiusM: 200, radiusMinM: 50, radiusMaxM: 500, language: 'pt', location: 'when_in_use', notifications: false, watched: 3});
    // Anything unexpected reads as the safe value.
    const odd = await client(vi.fn(async () => json(200, {available: true, enabled: 'yes', location: 'everywhere', radius_m: 'wide'}))).state();
    expect(odd).toMatchObject({enabled: false, location: null, radiusM: 150});
  });

  it('sends only the setting, never a position', async () => {
    const fetcher = vi.fn(async () => json(200, {available: true, enabled: true, radius_m: 300}));
    await client(fetcher).change({enabled: true, radiusM: 300, language: 'pt'});
    expect(fetcher).toHaveBeenCalledWith('/api/device/arrival', expect.objectContaining({method: 'PUT', body: JSON.stringify({enabled: true, radius_m: 300, language: 'pt'})}));
  });

  it('says why a change was not made', async () => {
    await expect(client(vi.fn(async () => json(403, {code: 'arrival.location_denied'}))).change({enabled: true})).rejects.toEqual(new ArrivalError('denied'));
    await expect(client(vi.fn(async () => json(503, {code: 'arrival.unavailable'}))).change({enabled: true})).rejects.toEqual(new ArrivalError('unavailable'));
    await expect(client(vi.fn(async () => json(500, {}))).change({enabled: false})).rejects.toEqual(new ArrivalError('failed'));
    await expect(client(vi.fn(async () => { throw new TypeError('gone'); })).change({enabled: false})).rejects.toEqual(new ArrivalError('failed'));
  });

  it('waits for a question, and reads its words and records as data', async () => {
    expect(await client(vi.fn(async () => new Response(null, {status: 204}))).nextPrompt()).toBeNull();
    const prompt = await client(vi.fn(async () => json(200, {accepted: false, question_here: 'Are you starting a job here?', accept: 'Start job', decline: 'Not now', records: [
      {object: 'p:visit', id: 'vis1', name: 'Boiler', action: 'start', version: 4},
      {object: 'p:visit', id: '', name: 'No id', action: 'start', version: 1},
      {object: 'p:visit', id: 'vis3', name: 'No version', action: 'start'},
    ]}))).nextPrompt();
    expect(prompt).toEqual({accepted: false, question: 'Are you starting a job here?', accept: 'Start job', decline: 'Not now', records: [{object: 'p:visit', id: 'vis1', name: 'Boiler', action: 'start', version: 4}]});
    await expect(client(vi.fn(async () => json(503, {code: 'arrival.unavailable'}))).nextPrompt()).rejects.toEqual(new ArrivalError('unavailable'));
  });
});
