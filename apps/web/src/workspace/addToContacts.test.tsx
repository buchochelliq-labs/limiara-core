// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {AddToContactsSettingsPage} from './AddToContactsSettingsPage';
import {createWorkspaceSettingsClient, WorkspaceSettingsError, type WorkspaceSettings, type WorkspaceSettingsClient} from './settings';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const workspaceId = '018f0000-0000-7000-8000-000000000001';
const text = (node: Element) => (node.textContent ?? '').replace(/[\u2068\u2069]/g, '');
const answer = (body: unknown, status = 200) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}});

/** A workspace's settings, which can be made to conflict or refuse a change. */
function workspace(contactsExportIos = false) {
  const state = {
    settings: {timeZone: null, effectiveTimeZone: 'UTC', defaultTheme: null, addressLookup: {}, contactsExportIos, version: 3} as WorkspaceSettings,
    refuse: null as WorkspaceSettingsError | null,
  };
  const client: WorkspaceSettingsClient = {
    get: vi.fn(async () => state.settings),
    update: async () => { throw new Error('the time zone is not changed here'); },
    setDefaultTheme: async () => { throw new Error('the theme is not changed here'); },
    setAddressLookup: async () => { throw new Error('address lookup is not changed here'); },
    setContactsExportIos: vi.fn(async (on: boolean, version: number) => {
      if (state.refuse) throw state.refuse;
      if (version !== state.settings.version) throw new WorkspaceSettingsError('conflict');
      state.settings = {...state.settings, contactsExportIos: on, version: version + 1};
      return state.settings;
    }),
  };
  return {state, client};
}

describe('the Add to Contacts setting in the client', () => {
  it('reads it, off unless the server says true, and changes it with the version read', async () => {
    const fetcher = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {}, contacts_export_ios: false, version: 0}))
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {}, contacts_export_ios: true, version: 1}))
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', address_lookup: {}, contacts_export_ios: 'yes', version: 2}))
      .mockResolvedValueOnce(answer({time_zone: null, effective_time_zone: 'UTC', version: 2}));
    const client = createWorkspaceSettingsClient(workspaceId, fetcher);
    expect((await client.get()).contactsExportIos).toBe(false);
    expect((await client.setContactsExportIos(true, 0)).contactsExportIos).toBe(true);
    const [url, init] = fetcher.mock.calls[1] ?? [];
    expect(url).toBe(`/api/v1/workspaces/${workspaceId}/objects/workspace-settings`);
    expect(init?.method).toBe('PUT');
    expect(JSON.parse(String(init?.body))).toEqual({contacts_export_ios: true, expected_version: 0});
    // Anything but true, or nothing at all, reads as off.
    expect((await client.get()).contactsExportIos).toBe(false);
    expect((await client.get()).contactsExportIos).toBe(false);
  });
});

let container: HTMLDivElement;
let root: Root;
beforeEach(() => { container = document.createElement('div'); document.body.append(container); root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); container.remove(); });

const toggle = async () => {
  const input = container.querySelector<HTMLInputElement>('input[role="switch"]');
  expect(input).not.toBeNull();
  await act(async () => { input?.click(); });
};

describe('Settings → Add to Contacts', () => {
  it('shows the switch, off by default, with its help, and saves each change at once', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddToContactsSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    const input = container.querySelector<HTMLInputElement>('input[role="switch"]');
    expect(input?.type).toBe('checkbox');
    expect(input?.checked).toBe(false);
    expect(text(container.querySelector(`label[for="${CSS.escape(input?.id ?? '')}"]`) as Element)).toBe('Allow Add to Contacts');
    const help = container.querySelector(`#${CSS.escape(input?.getAttribute('aria-describedby') ?? '')}`);
    expect(text(help as Element)).toBe('Members can save a customer to their iPhone’s Contacts. Saved contacts stay on the phone and Limiara can’t remove them.');

    await toggle();
    expect(client.setContactsExportIos).toHaveBeenLastCalledWith(true, 3);
    expect(state.settings.contactsExportIos).toBe(true);
    expect(container.querySelector<HTMLInputElement>('input[role="switch"]')?.checked).toBe(true);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Add to Contacts is on. Members can save customers to their iPhone’s Contacts.');

    await toggle();
    expect(client.setContactsExportIos).toHaveBeenLastCalledWith(false, 4);
    expect(state.settings.contactsExportIos).toBe(false);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Add to Contacts is off.');
  });

  it('reads the settings again after a conflict, and says when the server refuses', async () => {
    const {state, client} = workspace();
    await act(async () => { root.render(<AddToContactsSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    // Someone else turned it on meanwhile.
    state.settings = {...state.settings, contactsExportIos: true, version: 9};
    await toggle();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('Someone changed the workspace’s settings');
    expect(container.querySelector<HTMLInputElement>('input[role="switch"]')?.checked).toBe(true);

    state.refuse = new WorkspaceSettingsError('denied');
    await toggle();
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('You don’t have permission to change Add to Contacts.');
    expect(container.querySelector<HTMLInputElement>('input[role="switch"]')?.checked).toBe(true);
  });

  it('shows others whether it is on, without a switch', async () => {
    const {client} = workspace(true);
    await act(async () => { root.render(<AddToContactsSettingsPage workspaceId={workspaceId} canManage={false} client={client} />); });
    expect(container.querySelector('input')).toBeNull();
    expect(container.querySelector('button')).toBeNull();
    expect(text(container.querySelector('dl') as Element)).toBe('Allow Add to ContactsOn');
    expect(text(container)).toContain('Only members who can manage Add to Contacts can change this.');
    expect(client.setContactsExportIos).not.toHaveBeenCalled();
    const off = workspace(false).client;
    await act(async () => { root.render(<AddToContactsSettingsPage workspaceId={workspaceId} canManage={false} client={off} />); });
    expect(text(container.querySelector('dl') as Element)).toBe('Allow Add to ContactsOff');
  });

  it('offers to try again when the setting cannot be read', async () => {
    const {client} = workspace();
    client.get = vi.fn().mockRejectedValueOnce(new WorkspaceSettingsError('unavailable')).mockResolvedValue({timeZone: null, effectiveTimeZone: 'UTC', defaultTheme: null, addressLookup: {}, contactsExportIos: false, version: 0});
    await act(async () => { root.render(<AddToContactsSettingsPage workspaceId={workspaceId} canManage client={client} />); });
    expect(text(container)).toContain('The Add to Contacts setting could not be loaded.');
    const retry = [...container.querySelectorAll('button')].find(button => button.textContent === 'Try again');
    await act(async () => { retry?.click(); });
    expect(container.querySelector('input[role="switch"]')).not.toBeNull();
  });
});
