// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectsClient} from '../objects/api';
import {createRowsFixtureClient, ROWS_OBJECT} from '../objects/rowsFixture';
import {AppShell} from './AppShell';
import {shellFixture} from './data';
import type {ShellViewModel} from './types';

// A workspace kept only on this device has one member and no server. Its
// pages offer what works there, as with a server, and leave out what has no
// meaning: an offer that is always refused is a fault.
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLDivElement;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => { act(() => root.unmount()); container.remove(); window.localStorage.clear(); vi.unstubAllGlobals(); });

const base = shellFixture('ready');
const settle = () => act(async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const inMode = (mode: string | undefined): ShellViewModel => ({...base, apps: [], permissions: [...base.permissions, 'objects.manage'], workspaces: base.workspaces.map(item => ({...item, mode})) as ShellViewModel['workspaces']});
async function show(mode: string | undefined, route: string, client: ObjectsClient = createFixtureObjectsClient()) {
  await act(async () => { root.render(<AppShell model={inMode(mode)} route={route} onNavigate={() => undefined} onWorkspaceChange={() => undefined} onRetry={() => undefined} objectsClient={client} />); });
  await settle();
}
const text = () => (container.textContent ?? '').replace(/[\u2066-\u2069]/g, '');
const headings = () => [...container.querySelectorAll('main h2')].map(item => item.textContent);
const button = (name: string) => [...container.querySelectorAll('button')].find(item => (item.getAttribute('aria-label') ?? item.textContent ?? '').replace(/[\u2066-\u2069]/g, '').trim() === name);

describe('a record page in a workspace kept only on this device', () => {
  const project = async () => {
    const client = createFixtureObjectsClient();
    const [record] = (await client.listRecords('custom:project', {})).records;
    return {client, route: `/o/custom:project/${record?.id ?? ''}`};
  };

  it('has no sharing section, and never asks for shares', async () => {
    const {client, route} = await project();
    const shares = vi.spyOn(client, 'getSharing').mockRejectedValue(new ObjectsApiError('denied', 'local.unavailable'));
    await show('local', route, client);
    expect(text()).toContain('Details');
    expect(shares).not.toHaveBeenCalled();
    expect(text()).not.toContain('Sharing');
    expect(text()).not.toContain('Shares could not be loaded');
  });

  it.each([undefined, 'replica'])('keeps it with a server (%s)', async mode => {
    const {client, route} = await project();
    await show(mode, route, client);
    expect(headings()).toContain('Sharing');
  });

  it('points to the day in the recycle bin before a delete, and promises no number of days', async () => {
    const {client, route} = await project();
    await show('local', route, client);
    await act(async () => { button('Delete')?.click(); });
    const dialog = container.querySelector('[role="alertdialog"]')?.textContent ?? '';
    expect(dialog).toContain('It moves to the recycle bin, where it can be restored until the day shown there.');
    expect(dialog).not.toContain('15 days');
  });

  it('says 15 days with a server', async () => {
    const {client, route} = await project();
    await show(undefined, route, client);
    await act(async () => { button('Delete')?.click(); });
    expect(container.querySelector('[role="alertdialog"]')?.textContent).toContain('restored for 15 days');
  });
});

describe('the settings of a workspace kept only on this device', () => {
  it('leave out the members and devices of a server', async () => {
    await show('local', '/settings');
    const links = [...container.querySelectorAll('.settings-links strong')].map(item => item.textContent);
    expect(links).toContain('Object Manager');
    expect(links).toContain('Record drafts');
    expect(links).not.toContain('Members');
    expect(links).not.toContain('Devices');
    await show(undefined, '/settings');
    const all = [...container.querySelectorAll('.settings-links strong')].map(item => item.textContent);
    expect(all).toContain('Members');
    expect(all).toContain('Devices');
  });

  it('show no section of the Object Manager that would be refused', async () => {
    const client = createRowsFixtureClient();
    const route = `/settings/objects/${encodeURIComponent(ROWS_OBJECT)}`;
    await show(undefined, route, client);
    const refused = ['Automations', 'Assistant access', 'Access by role'];
    const server = headings();
    expect(server).toEqual(expect.arrayContaining(refused));
    expect([...container.querySelectorAll('button')].filter(item => item.textContent === 'Access').length).toBeGreaterThan(0);
    act(() => root.unmount());
    root = createRoot(container);
    await show('local', route, client);
    expect(headings()).toEqual(server.filter(heading => !refused.includes(heading ?? '')));
    expect([...container.querySelectorAll('button')].filter(item => item.textContent === 'Access')).toEqual([]);
    act(() => root.unmount());
    root = createRoot(container);
    await show('local', '/settings/objects', client);
    expect(text()).toContain('Object Manager');
    expect(headings()).not.toContain('Assistant access');
  });
});
