import {afterEach, describe, expect, it, vi} from 'vitest';
import {loadWorkspaceNavigation, WorkspaceRequestSequence} from './data';

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('workspace activation navigation', () => {
  it('rejects a stale workspace response after a newer request begins', () => {
    const requests = new WorkspaceRequestSequence();
    const previousWorkspace = requests.begin();
    const activeWorkspace = requests.begin();
    expect(requests.isCurrent(previousWorkspace)).toBe(false);
    expect(requests.isCurrent(activeWorkspace)).toBe(true);
  });

  it('returns the opaque activation revision and server-filtered order', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({
        revision: 'opaque-revision',
        permissions: ['contacts.people.write', 'contacts.people.read'],
        navigation: [
          {id: 'later', label: 'Later', route: '/later', order: 200},
          {id: 'first', label: 'First', route: '/first', order: 10},
        ],
      }),
    }));

    await expect(loadWorkspaceNavigation('workspace-a')).resolves.toEqual({
      revision: 'opaque-revision',
      permissions: ['contacts.people.read', 'contacts.people.write'],
      navigation: [
        {id: 'first', label: 'First', route: '/first', order: 10},
        {id: 'later', label: 'Later', route: '/later', order: 200},
      ],
      drafts: null,
      apps: [],
      guidedCreates: [],
      // No themes block: Original is the default and nothing else is offered (ADR 0047 §8).
      themes: {default: 'original', offered: []},
    });
  });

  it('reads guided creates as inert data (ADR 0046 §8)', async () => {
    const guided = {id: 'example.service:new_request', plugin: 'example.service', label: 'New request', object: 'example.service:request', steps: [{name: 'work', kind: 'fields', title: 'What is needed?', fields: ['name']}]};
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ok: true, status: 200, json: async () => ({revision: 'r', permissions: [], navigation: [], guided_creates: [guided, {...guided, id: 'example.service:evil', steps: [{name: 'x', kind: 'run_code', title: 'Run'}]}]})}));
    const activation = await loadWorkspaceNavigation('workspace-a');
    expect(activation.guidedCreates.map(entry => entry.id)).toEqual(['example.service:new_request']);
    expect(activation.guidedCreates[0]?.steps.map(step => step.kind)).toEqual(['fields', 'review']);
  });

  it('reads apps as inert data and drops malformed ones (ADR 0041 §6)', async () => {
    const respond = (apps: unknown) => vi.fn().mockResolvedValue({ok: true, status: 200, json: async () => ({revision: 'r', permissions: [], navigation: [], apps})});
    const lead = {id: 'objects.platform.sales:lead', kind: 'object', label: 'Leads', route: '/o/platform.sales:lead', object: 'platform.sales:lead'};
    vi.stubGlobal('fetch', respond([
      {id: 'platform.sales:sales', label: 'Sales', description: 'Leads and pipeline', icon: 'sales', items: [
        lead,
        {id: 'board', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity?view=board', object: 'platform.sales:opportunity', view: 'board'},
        {id: 'evil', kind: 'object', label: 'Evil', route: 'javascript:alert(1)'},
        {id: 'away', kind: 'object', label: 'Away', route: '//example.org/o/x'},
        {id: 'odd', kind: 'script', label: 'Odd', route: '/odd'},
      ]},
      {id: 'empty', label: 'Empty', icon: 'tasks', items: [{id: 'evil', kind: 'object', label: 'Evil', route: 'https://example.org'}]},
      {id: 'platform.sales:sales', label: 'Twice', icon: 'sales', items: [lead]},
      'not an app',
    ]));
    const {apps} = await loadWorkspaceNavigation('workspace-a');
    expect(apps).toEqual([{id: 'platform.sales:sales', label: 'Sales', description: 'Leads and pipeline', icon: 'sales', items: [
      lead,
      {id: 'board', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity?view=board', object: 'platform.sales:opportunity', view: 'board'},
    ]}]);
    for (const bad of [null, {}, 'apps', [null]]) {
      vi.stubGlobal('fetch', respond(bad));
      await expect(loadWorkspaceNavigation('workspace-a')).resolves.toMatchObject({apps: []});
    }
  });

  it('reads the drafts block and refuses a malformed one (ADR 0036 §3)', async () => {
    const respond = (drafts: unknown) => vi.fn().mockResolvedValue({ok: true, status: 200, json: async () => ({revision: 'r', permissions: [], navigation: [], drafts})});
    vi.stubGlobal('fetch', respond({store: 'browser', expiry_days: 7, max_drafts: 50, max_bytes: 1048576}));
    await expect(loadWorkspaceNavigation('workspace-a')).resolves.toMatchObject({drafts: {store: 'browser', expiryDays: 7, maxDrafts: 50, maxBytes: 1048576}});
    for (const bad of [null, {store: 'disk', expiry_days: 7, max_drafts: 50, max_bytes: 1}, {store: 'browser', expiry_days: 0, max_drafts: 50, max_bytes: 1}, {store: 'browser', expiry_days: 91, max_drafts: 50, max_bytes: 1}]) {
      vi.stubGlobal('fetch', respond(bad));
      await expect(loadWorkspaceNavigation('workspace-a')).resolves.toMatchObject({drafts: null});
    }
  });

  it('fails closed instead of restoring fixture navigation on an API error', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
      ok: false,
      status: 503,
      json: async () => ({status: 503, detail: 'temporarily unavailable'}),
    }));

    await expect(loadWorkspaceNavigation('workspace-a')).rejects.toMatchObject({status: 503});
  });
});
