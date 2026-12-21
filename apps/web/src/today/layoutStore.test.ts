// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {readCardLayout, writeCardLayout, type CardLayout} from './layout';
import {createDashboardLayoutClient, createLayoutPersistence, DashboardLayoutError, layoutFromApi, layoutToApi, type DashboardLayoutClient} from './layoutStore';

const scope = {workspaceId: 'ws1', memberId: 'usr-ana', appId: 'p.x:jobs'};
const kept: CardLayout = {order: ['p.x:b', 'p.x:a'], hidden: ['p.x:c'], sizes: {'p.x:b': 'large', 'p.x:a': 'small', 'p.x:next': 'medium'}};

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
});

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

describe('the workspace\'s copy of an arrangement (ADR 0048 §5)', () => {
  it('reads the member\'s arrangement, or none, from the app\'s layout route', async () => {
    const fetcher = vi.fn(async () => json({app: 'p.x:jobs', arranged: true, widgets: [{id: 'p.x:b', size: 'large'}, {id: 'p.x:a', size: 'small'}, {id: 'p.x:b', size: 'small'}], hidden: ['p.x:c', 'p.x:c'], updated_at: '2026-12-21T10:00:00Z'}));
    const client = createDashboardLayoutClient('ws 1', fetcher as unknown as typeof fetch);
    expect(await client.get('p.x:jobs')).toEqual({order: ['p.x:b', 'p.x:a'], hidden: ['p.x:c'], sizes: {'p.x:b': 'large', 'p.x:a': 'small'}});
    expect(fetcher).toHaveBeenCalledWith('/api/v1/workspaces/ws%201/apps/p.x%3Ajobs/layout', expect.objectContaining({credentials: 'same-origin', cache: 'no-store'}));
    fetcher.mockResolvedValueOnce(json({app: 'p.x:jobs', arranged: false, widgets: [], hidden: [], updated_at: null}));
    expect(await client.get('p.x:jobs')).toBeUndefined();
  });

  it('keeps every card once with its size, and resets with DELETE', async () => {
    const fetcher = vi.fn(async () => json({}));
    const client = createDashboardLayoutClient('ws1', fetcher as unknown as typeof fetch);
    await client.put('p.x:jobs', kept);
    const [, init] = fetcher.mock.calls[0] as unknown as [string, RequestInit];
    expect(init.method).toBe('PUT');
    expect(JSON.parse(String(init.body))).toEqual({widgets: [{id: 'p.x:b', size: 'large'}, {id: 'p.x:a', size: 'small'}, {id: 'p.x:next', size: 'medium'}], hidden: ['p.x:c']});
    expect(layoutToApi({order: ['a'], hidden: [], sizes: {}}).widgets).toEqual([{id: 'a', size: 'medium'}]);
    fetcher.mockResolvedValueOnce(new Response(null, {status: 204}));
    await client.reset('p.x:jobs');
    expect((fetcher.mock.calls[1] as unknown as [string, RequestInit])[1].method).toBe('DELETE');
  });

  it('says a host that refuses or does not know the route keeps none, and tells other failures apart', async () => {
    for (const [status, reason] of [[403, 'unserved'], [404, 'unserved'], [405, 'unserved'], [400, 'invalid'], [500, 'unavailable']] as const) {
      const client = createDashboardLayoutClient('ws1', vi.fn(async () => json({code: 'x'}, status)) as unknown as typeof fetch);
      await expect(client.get('p.x:jobs')).rejects.toMatchObject({reason});
    }
    const offline = createDashboardLayoutClient('ws1', vi.fn(async () => { throw new TypeError('offline'); }) as unknown as typeof fetch);
    await expect(offline.put('p.x:jobs', kept)).rejects.toMatchObject({reason: 'unavailable'});
  });

  it('reads an answer of another shape as invalid, never as an arrangement', () => {
    for (const body of [null, [], {}, {arranged: 'yes', widgets: [], hidden: []}, {arranged: true, widgets: {}, hidden: []}, {arranged: true, widgets: [{id: 'a', size: 'huge'}], hidden: []}, {arranged: true, widgets: [{id: '', size: 'small'}], hidden: []}, {arranged: true, widgets: [], hidden: [3]}, {arranged: true, widgets: Array.from({length: 31}, (_, index) => ({id: `c${index}`, size: 'small'})), hidden: []}]) {
      expect(() => layoutFromApi(body), JSON.stringify(body)?.slice(0, 60)).toThrow(DashboardLayoutError);
    }
  });
});

describe('where an arrangement is kept', () => {
  const client = (overrides: Partial<DashboardLayoutClient> = {}): DashboardLayoutClient => ({get: vi.fn(async () => undefined), put: vi.fn(async () => undefined), reset: vi.fn(async () => undefined), ...overrides});
  const refusing = () => client({
    get: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
    put: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
    reset: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
  });

  it('is the workspace where the host keeps arrangements, and the device copy moves there on the next change', async () => {
    writeCardLayout(scope, {order: ['p.x:a'], hidden: [], sizes: {}});
    const workspace = client();
    const persistence = createLayoutPersistence(scope, workspace);
    // Nothing kept in the workspace yet: the device's older copy still shows.
    expect(await persistence.load()).toEqual({layout: {order: ['p.x:a'], hidden: [], sizes: {}}, home: 'workspace'});
    expect(await persistence.save(kept)).toBe('workspace');
    expect(workspace.put).toHaveBeenCalledWith('p.x:jobs', kept);
    expect(readCardLayout(scope)).toBeUndefined();
    expect(await persistence.save(undefined)).toBe('workspace');
    expect(workspace.reset).toHaveBeenCalledWith('p.x:jobs');
  });

  it('prefers the workspace\'s copy to the device\'s', async () => {
    writeCardLayout(scope, {order: ['p.x:a'], hidden: [], sizes: {}});
    const persistence = createLayoutPersistence(scope, client({get: vi.fn(async () => kept)}));
    expect((await persistence.load()).layout).toEqual(kept);
  });

  it('is this device where the host keeps none', async () => {
    const host = refusing();
    const persistence = createLayoutPersistence(scope, host);
    expect(await persistence.load()).toEqual({layout: undefined, home: 'device'});
    expect(await persistence.save(kept)).toBe('device');
    expect(host.put).not.toHaveBeenCalled();
    expect(readCardLayout(scope)).toEqual(kept);
    // Without a load first, the refusal of a save sends it to the device too.
    const fresh = refusing();
    expect(await createLayoutPersistence(scope, fresh).save(undefined)).toBe('device');
    expect(fresh.reset).toHaveBeenCalledTimes(1);
    expect(readCardLayout(scope)).toBeUndefined();
  });

  it('shows the device\'s copy while offline, and fails a save it cannot make anywhere', async () => {
    writeCardLayout(scope, kept);
    const offline = client({get: vi.fn(async () => { throw new DashboardLayoutError('unavailable'); }), put: vi.fn(async () => { throw new DashboardLayoutError('unavailable'); })});
    const persistence = createLayoutPersistence(scope, offline);
    expect(await persistence.load()).toEqual({layout: kept, home: 'device'});
    // Offline is not a host that keeps none: the save still goes to the workspace, and fails.
    await expect(persistence.save(kept)).rejects.toMatchObject({reason: 'unavailable'});
    // A device whose storage refuses fails too.
    const host = refusing();
    vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('blocked'); });
    await expect(createLayoutPersistence(scope, host).save(kept)).rejects.toBeInstanceOf(DashboardLayoutError);
  });
});
