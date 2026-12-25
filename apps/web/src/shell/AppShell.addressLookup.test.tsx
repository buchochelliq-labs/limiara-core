// @vitest-environment happy-dom
import {act, useContext} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient} from '../objects/api';
import {AddressLookupContext, type AddressLookupContextValue} from '../workspace/AddressFinder';
import {AppShell} from './AppShell';
import {shellFixture} from './data';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const given = vi.hoisted(() => ({lookup: undefined as unknown}));
vi.mock('../device/session', async importOriginal => ({...await importOriginal<typeof import('../device/session')>(), inDeviceShell: () => true}));
vi.mock('../today/TodayCards', () => ({TodayCards: () => { given.lookup = useContext(AddressLookupContext); return null; }}));

let root: Root | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { act(() => root?.unmount()); container?.remove(); });

async function turnOnIn(mode: string | undefined, permissions: string[]) {
  const base = shellFixture('ready');
  const app = {id: 'acme.rounds:rounds', label: 'Rounds', icon: 'service', items: [{id: 'reports', kind: 'reports' as const, label: 'Reports', route: '/reports'}], cards: [{id: 'acme.rounds:today', plugin: 'acme.rounds', label: 'Today', presentation: 'list' as const, route: '/o/acme.rounds:stop'}]};
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  given.lookup = undefined;
  await act(async () => {
    root?.render(<AppShell model={{...base, apps: [app], permissions, workspaces: base.workspaces.map(item => ({...item, mode}))}} route="/" onNavigate={vi.fn()} onWorkspaceChange={vi.fn()} onRetry={vi.fn()} objectsClient={createFixtureObjectsClient()} />);
  });
  const lookup = given.lookup as AddressLookupContextValue | null | undefined;
  expect(lookup?.client).toBeDefined();
  act(() => root?.unmount());
  container.remove();
  return lookup?.turnOn;
}

it('lets a member turn address lookup on only where the device may change it', async () => {
  expect(await turnOnIn('local', ['maps.settings.manage'])).toBeDefined();
  expect(await turnOnIn('local', [])).toBeUndefined();
  // A synced device leaves the workspace's settings to the server.
  expect(await turnOnIn('replica', ['maps.settings.manage'])).toBeUndefined();
});

it.each([
  [{}, {saved_ios: true}],
  [{ios: true}, {saved_ios: true}],
  // Lookup off is off for saved addresses too, so both are turned on.
  [{ios: false}, {ios: true, saved_ios: true}],
  [{ios: false, saved_ios: false}, {ios: true, saved_ios: true}],
])('decides about saved addresses from the map, with %j before', async (before, change) => {
  const turnOn = await turnOnIn('local', ['maps.settings.manage']);
  const answered = (lookup: object) => new Response(JSON.stringify({time_zone: null, effective_time_zone: 'UTC', address_lookup: lookup, version: 4}), {headers: {'content-type': 'application/json'}});
  const fetcher = vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(answered(before)).mockResolvedValueOnce(answered(change));
  await turnOn?.();
  expect(JSON.parse(String(fetcher.mock.calls[1]?.[1]?.body))).toEqual({address_lookup: change, expected_version: 4});
  fetcher.mockRestore();
});
