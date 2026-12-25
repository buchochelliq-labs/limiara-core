// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {activeAppItem, allFeaturesAppId, appForRoute, appPreferenceKey, defaultApp, memberDefaultApp, readAppChoice, shellApps, writeAppChoice, writeOpeningApp, type ShellApp} from './apps';
import type {AppContribution, NavigationContribution} from './types';

const sales: AppContribution = {id: 'platform.sales:sales', label: 'Sales', icon: 'sales', items: [
  {id: 'objects.platform.sales:lead', kind: 'object', label: 'Leads', route: '/o/platform.sales:lead', object: 'platform.sales:lead'},
  {id: 'objects.platform.sales:opportunity', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity', object: 'platform.sales:opportunity'},
  {id: 'objects.platform.sales:opportunity.board', kind: 'object', label: 'Opportunities', route: '/o/platform.sales:opportunity?view=board', object: 'platform.sales:opportunity', view: 'board'},
  {id: 'reports', kind: 'reports', label: 'Reports', route: '/reports'},
]};
const jobs: AppContribution = {id: 'example.jobs:jobs', label: 'Jobs', icon: 'jobs', items: [
  {id: 'objects.example.jobs:job', kind: 'object', label: 'Jobs', route: '/o/example.jobs:job', object: 'example.jobs:job'},
  {id: 'objects.platform.sales:lead', kind: 'object', label: 'Leads', route: '/o/platform.sales:lead', object: 'platform.sales:lead'},
]};
const navigation: NavigationContribution[] = [
  {id: 'objects.platform.sales:lead', label: 'Leads', route: '/o/platform.sales:lead'},
  {id: 'objects.platform.sales:opportunity', label: 'Opportunities', route: '/o/platform.sales:opportunity'},
  {id: 'objects.example.jobs:job', label: 'Jobs', route: '/o/example.jobs:job'},
  {id: 'reports', label: 'Reports', route: '/reports'},
];
const scope = {workspaceId: 'ws-1', memberId: 'member-1'};

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
});

describe('apps in the shell (ADR 0041 §6)', () => {
  it('offers "All features" alone when no app is contributed, as before apps', () => {
    const apps = shellApps([], navigation);
    expect(apps.map(app => app.id)).toEqual([allFeaturesAppId]);
    expect(apps[0]?.items.map(item => item.route)).toEqual(navigation.map(item => item.route));
    expect(shellApps(undefined, []).map(app => app.id)).toEqual([allFeaturesAppId]);
  });

  it('adds "All features" after the apps only when a feature is in none of them', () => {
    expect(shellApps([sales, jobs], navigation).map(app => app.id)).toEqual([sales.id, jobs.id]);
    const withContacts = [...navigation, {id: 'contacts', label: 'People', route: '/contacts'}];
    expect(shellApps([sales], withContacts).map(app => app.id)).toEqual([sales.id, allFeaturesAppId]);
    // An app the host left empty is never offered.
    expect(shellApps([{...jobs, items: []}, sales], navigation.slice(0, 2)).map(app => app.id)).toEqual([sales.id]);
  });

  it('opens the device choice, then the member default, then the first app', () => {
    const apps = shellApps([sales, jobs], navigation);
    expect(defaultApp(apps, {})?.id).toBe(sales.id);
    expect(defaultApp(apps, {member: jobs.id})?.id).toBe(jobs.id);
    expect(defaultApp(apps, {member: jobs.id, device: sales.id})?.id).toBe(sales.id);
    expect(memberDefaultApp(apps, {member: jobs.id, device: sales.id})?.id).toBe(jobs.id);
  });

  it('keeps one app to open, in place of a choice made for this device only', () => {
    const apps = shellApps([sales, jobs], navigation);
    const choices = () => ({device: readAppChoice('device', scope), member: readAppChoice('default', scope)});
    writeAppChoice('device', scope, sales.id);
    expect(writeOpeningApp(scope, jobs.id)).toBe(true);
    expect(choices()).toEqual({device: undefined, member: jobs.id});
    expect(defaultApp(apps, choices())?.id).toBe(jobs.id);
    // Refused by the storage, it says so and the earlier choice stands.
    const refuse = vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('refused'); });
    expect(writeOpeningApp(scope, sales.id)).toBe(false);
    refuse.mockRestore();
    expect(defaultApp(apps, choices())?.id).toBe(jobs.id);
  });

  it('forgets the choice for this device only once the new one is kept', () => {
    writeAppChoice('device', scope, sales.id);
    // Full storage refuses to write and still removes.
    const kept = window.localStorage;
    const full = vi.spyOn(window, 'localStorage', 'get').mockReturnValue({
      getItem: (key: string) => kept.getItem(key),
      removeItem: (key: string) => kept.removeItem(key),
      setItem: () => { throw new Error('full'); },
    } as unknown as Storage);
    expect(writeOpeningApp(scope, jobs.id)).toBe(false);
    full.mockRestore();
    expect(readAppChoice('device', scope)).toBe(sales.id);
  });

  it('treats an app that opens the pages of a plugin that keeps its own like any other', () => {
    const people = {id: 'objects.platform.contacts:person', kind: 'object' as const, label: 'People', route: '/contacts', object: 'platform.contacts:person'};
    const organisations = {id: 'objects.platform.contacts:organisation', kind: 'object' as const, label: 'Organisations', route: '/contacts/organisations', object: 'platform.contacts:organisation'};
    const own: AppContribution = {...jobs, items: [...jobs.items.slice(0, 1), people, organisations]};
    const pages: NavigationContribution[] = [...navigation, {id: 'contacts', label: 'People', route: '/contacts'}, {id: 'contacts-organisations', label: 'Organisations', route: '/contacts/organisations'}];
    const apps = shellApps([sales, own], pages);
    expect(apps.map(app => app.id), 'every feature is in an app').toEqual([sales.id, jobs.id]);
    expect(activeAppItem(apps[1], '/contacts/people/per1')).toBe(people);
    expect(activeAppItem(apps[1], '/contacts/organisations/org1')).toBe(organisations);
    // A saved link to the generic page still finds it.
    expect(appForRoute(apps, apps[0], '/o/platform.contacts:person/per1')?.id).toBe(jobs.id);
  });

  it('skips a stored default the member can no longer use', () => {
    const apps = shellApps([jobs], navigation.slice(2, 3));
    expect(defaultApp(apps, {device: sales.id, member: sales.id})?.id).toBe(jobs.id);
    expect(defaultApp(apps, {device: 'gone', member: jobs.id})?.id).toBe(jobs.id);
    expect(defaultApp([], {member: jobs.id})).toBeUndefined();
  });

  it('opens a deep link in the first app that has its object, for the visit only', () => {
    const apps: ShellApp[] = shellApps([sales, jobs], navigation);
    const [salesApp, jobsApp] = apps;
    // A record of an object the current app has stays in it.
    expect(appForRoute(apps, jobsApp, '/o/platform.sales:lead/led-1')?.id).toBe(jobs.id);
    // One it lacks moves to the first app that has it.
    expect(appForRoute(apps, jobsApp, '/o/platform.sales:opportunity/opp-1')?.id).toBe(sales.id);
    expect(appForRoute(apps, salesApp, '/o/example.jobs:job')?.id).toBe(jobs.id);
    expect(appForRoute(apps, jobsApp, '/reports/report-1')?.id).toBe(sales.id);
    // When no app has it, the current app's navigation is kept.
    expect(appForRoute(apps, jobsApp, '/o/custom:ticket/tic-1')?.id).toBe(jobs.id);
    // Pages every app shares keep the current app.
    for (const route of ['/', '/settings', '/settings/objects', '/users/usr-1', '/search', '/drafts']) {
      expect(appForRoute(apps, jobsApp, route)?.id).toBe(jobs.id);
    }
  });

  it('marks the item of the view the address asks for', () => {
    const [app] = shellApps([sales], navigation);
    expect(activeAppItem(app, '/o/platform.sales:opportunity', '?view=board')?.id).toBe('objects.platform.sales:opportunity.board');
    expect(activeAppItem(app, '/o/platform.sales:opportunity')?.id).toBe('objects.platform.sales:opportunity');
    expect(activeAppItem(app, '/o/platform.sales:opportunity/opp-1')?.id).toBe('objects.platform.sales:opportunity');
    expect(activeAppItem(app, '/reports/rep-1')?.id).toBe('reports');
    expect(activeAppItem(app, '/settings')).toBeUndefined();
  });

  it('keeps choices per workspace and member, and survives storage that fails', () => {
    expect(appPreferenceKey('default', scope)).toBe('limiara.apps.default.ws-1.member-1');
    expect(appPreferenceKey('device', {workspaceId: 'ws 2', memberId: 'm.1'})).toBe('limiara.apps.device.ws%202.m.1');
    expect(writeAppChoice('default', scope, sales.id)).toBe(true);
    expect(readAppChoice('default', scope)).toBe(sales.id);
    expect(readAppChoice('default', {...scope, memberId: 'member-2'})).toBeUndefined();
    expect(readAppChoice('device', scope)).toBeUndefined();
    expect(writeAppChoice('default', scope, undefined)).toBe(true);
    expect(readAppChoice('default', scope)).toBeUndefined();
    vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('blocked'); });
    expect(readAppChoice('default', scope)).toBeUndefined();
    expect(writeAppChoice('device', scope, sales.id)).toBe(false);
  });
});
