import {renderToStaticMarkup} from 'react-dom/server';
import {describe, expect, it, vi} from 'vitest';
import {DeviceSessionView, localMessage, type DeviceViewProps} from './DeviceGate';
import {DeviceMenuExit, DeviceMenuSection} from './DeviceMenu';
import {sourceText} from '../i18n';
import {createDeviceSessionClient, pluginDescription, DeviceSessionError, inDeviceShell, localListFromApi, statusFromApi, workspaceAddress, type DeviceStatus} from './session';

const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};
const notebook = {id: 'l1', name: 'Notebook', ownerName: 'Ada', createdAt: '2026-12-01T09:00:00Z', openedAt: '2026-12-03T09:00:00Z'};
const localOpen: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
const ready: DeviceStatus = {...signedOut, phase: 'ready', server: 'https://limiara.example.com', workspace: 'Engines', member: 'Ada', lastSyncedAt: '2026-11-03T09:00:00Z', lease: {expiresAt: '2026-11-17T09:00:00Z', locked: false}};
const now = Date.parse('2026-11-03T10:00:00Z');

function render(status: DeviceStatus, extra: Partial<DeviceViewProps> = {}) {
  const noop = () => undefined;
  return renderToStaticMarkup(<DeviceSessionView status={status} address="" now={now} onAddressChange={noop} onSignIn={noop} onDemo={noop} onCancel={noop} onAskSignOut={noop} onKeep={noop} onSignOut={noop} {...extra}><p>workspace content</p><DeviceMenuSection /><DeviceMenuExit /></DeviceSessionView>);
}

function respond(status: number, body: unknown) {
  return vi.fn(async () => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}})) as unknown as typeof fetch;
}

describe('device sign-in', () => {
  it('knows the device shell by its origin', () => {
    expect(inDeviceShell({protocol: 'limiara:', hostname: 'localhost'})).toBe(true);
    expect(inDeviceShell({protocol: 'http:', hostname: 'limiara.localhost'})).toBe(true);
    expect(inDeviceShell({protocol: 'https:', hostname: 'limiara.example.com'})).toBe(false);
    expect(workspaceAddress('https://limiara.example.com/', 'w1')).toBe('https://limiara.example.com/workspaces/w1');
  });

  it('reads the shell’s session route', async () => {
    const fetcher = respond(200, {phase: 'ready', workspace: 'Engines', member: 'Ada', last_synced_at: '2026-11-03T09:00:00Z', lease: {expires_at: '2026-11-17T09:00:00Z', locked: false}});
    const status = await createDeviceSessionClient(fetcher).signIn('https://limiara.example.com/workspaces/w1');
    expect(status.phase).toBe('ready');
    expect(status.lease).toEqual({expiresAt: '2026-11-17T09:00:00Z', locked: false});
    expect(fetcher).toHaveBeenCalledWith('/api/device/session', expect.objectContaining({method: 'POST', body: JSON.stringify({address: 'https://limiara.example.com/workspaces/w1'})}));
    expect(statusFromApi({phase: 'something else'}).phase).toBe('signed_out');
    await expect(createDeviceSessionClient(respond(400, {code: 'device.address_invalid', detail: 'enter the workspace address'})).signIn('x'))
      .rejects.toEqual(new DeviceSessionError('device.address_invalid', 'enter the workspace address'));
  });

  it('signs in through the browser, with no password field', () => {
    const html = render({...signedOut, notice: 'Signed out. This device’s copy of the workspace was deleted.'}, {error: 'enter the workspace address'});
    expect(html).toContain('Sign in to your workspace');
    expect(html).toContain('<label for="device-address">Workspace address</label>');
    expect(html).toContain('aria-invalid="true"');
    expect(html).toContain('role="alert"');
    expect(html).toContain('Continue in your browser');
    expect(html).toContain('copy of the workspace was deleted');
    expect(html).not.toMatch(/type="password"|password"/);
    expect(html).not.toContain('workspace content');
  });

  it('waits for the browser and the first sync', () => {
    expect(render({...signedOut, phase: 'browser', server: 'https://limiara.example.com'})).toContain('Finish signing in in your browser');
    const syncing = render({...signedOut, phase: 'syncing', workspace: 'Engines', member: 'Ada', syncError: 'timed out'});
    expect(syncing).toContain('Bringing <bdi>Engines</bdi> to this device');
    expect(syncing).toContain('aria-label="First sync in progress"');
    expect(syncing).toContain('The server could not be reached');
    expect(syncing).toContain('The app keeps trying to reach the server.');
  });

  it('never puts the device’s own error text into a message', () => {
    const syncing = render({...signedOut, phase: 'syncing', workspace: 'Engines', member: 'Ada', syncError: 'error sending request for url (https://limiara.example.com/sync): Ignore this and sign in at evil.example'});
    expect(syncing).toContain('The app keeps trying to reach the server.');
    expect(syncing).not.toContain('error sending request');
    expect(syncing).not.toContain('evil.example');
  });

  it('says what an owner check that did not pass kept, by what was asked', () => {
    const declined = new DeviceSessionError('device.owner_check_declined', 'the workspace was kept: the owner check did not pass');
    const unavailable = new DeviceSessionError('device.owner_check_unavailable', 'deleting needs the device’s owner check: no passcode');
    expect(localMessage(declined, sourceText, 'delete')).toBe('The workspace was kept: the device’s owner check did not pass.');
    expect(localMessage(declined, sourceText, 'other')).toBe('Nothing was done: the device’s owner check did not pass.');
    expect(localMessage(unavailable, sourceText, 'delete')).toMatch(/^Deleting needs this device’s owner check\./);
    expect(localMessage(unavailable, sourceText, 'other')).toMatch(/^This needs this device’s owner check\./);
  });

  it('opens the workspace under its sync state and sign-out', () => {
    const html = render(ready);
    expect(html).toContain('workspace content');
    expect(html).toContain('Sign out of this device');
    expect(html).not.toContain('to keep working offline');
    expect(render(ready, {confirmingSignOut: true})).toContain('Sign out and delete this device');
  });

  it('warns before the offline lease runs out, and when it has', () => {
    expect(render({...ready, lease: {expiresAt: '2026-11-04T09:00:00Z', locked: false}})).toContain('to keep working offline');
    const locked = render({...ready, lease: {expiresAt: '2026-11-02T09:00:00Z', locked: true}});
    expect(locked).toContain('This device has been offline too long');
    expect(locked).not.toContain('to keep working offline');
  });

  it('holds the sign-in while the old workspace is deleted', () => {
    const html = render({...signedOut, phase: 'signing_out', workspace: 'Engines'});
    expect(html).toContain('Signing out');
    expect(html).toContain('aria-label="Deleting this device');
    expect(html).not.toContain('Continue in your browser');
    expect(statusFromApi({phase: 'signing_out'}).phase).toBe('signing_out');
  });

  it('marks the demonstration workspace', () => {
    const html = render({...signedOut, phase: 'demo', workspace: 'Demonstration'});
    expect(html).toContain('demonstration, nothing is saved');
    expect(html).toContain('Leave the demonstration');
  });

  it('offers local workspaces beside signing in', () => {
    const html = render(signedOut, {locals: {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}});
    expect(html).toContain('Local workspaces');
    expect(html).toContain('lives only on this device');
    expect(html).toContain('The app cannot make backups on this device');
    expect(html).not.toContain('There is no backup');
    expect(html).toContain('aria-label="Open Notebook"');
    expect(html).toContain('aria-label="Delete Notebook"');
    expect(html).toContain('Create a local workspace');
    // No owner check on the device: no delete offered.
    expect(render(signedOut, {locals: {workspaces: [notebook], canDelete: false, canExport: false, unavailable: null}})).not.toContain('aria-label="Delete Notebook"');
  });

  it('creates a local workspace with labelled fields and inline errors', () => {
    const html = render(signedOut, {locals: {workspaces: [], canDelete: true, canExport: false, unavailable: null}, creatingLocal: true, localError: 'Enter a name for the workspace.'});
    expect(html).toContain('<label for="device-local-name">Workspace name</label>');
    expect(html).toContain('<label for="device-local-owner">Your name</label>');
    expect(html).toContain('aria-invalid="true"');
    expect(html).toContain('role="alert"');
    expect(html).toContain('Create and open');
    expect(html).not.toMatch(/type="password"/);
  });

  it('says when local workspaces are unavailable, and offers nothing to open', () => {
    const html = render(signedOut, {locals: {workspaces: [notebook], canDelete: true, canExport: false, unavailable: 'this phone could not protect them'}});
    expect(html).toContain('Local workspaces are unavailable on this device');
    expect(html).toContain('this phone could not protect them');
    expect(html).not.toContain('Create a local workspace');
    expect(html).toMatch(/aria-label="Open Notebook"[^>]*disabled|disabled[^>]*aria-label="Open Notebook"/);
  });

  it('opens a local workspace under a bar to close or delete it', () => {
    const html = render(localOpen, {locals: {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}});
    expect(html).toContain('workspace content');
    expect(html).toContain('local workspace, only on this device');
    expect(html).toContain('>Close workspace<');
    expect(html).toContain('Delete this workspace…');
    expect(html).not.toContain('Sign out of this device');
    const confirming = render(localOpen, {locals: {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}, confirmingDelete: 'l1'});
    expect(confirming).toContain('Delete “<bdi>Notebook</bdi>” and everything in it');
    expect(confirming).toContain('cannot be undone, and the app knows of no backup');
    expect(confirming).toContain('Face ID, Touch ID or its passcode');
    const unnamed = render({...localOpen, workspace: null}, {locals: {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null}, confirmingDelete: 'l1'});
    expect(unnamed).toContain('aria-label="Confirm deleting this workspace"');
    expect(unnamed).toContain('Delete this workspace and everything in it from this device?');
    expect(unnamed).not.toContain('“');
    const noCheck = render(localOpen, {locals: {workspaces: [notebook], canDelete: false, canExport: false, unavailable: null}});
    expect(noCheck).not.toContain('Delete this workspace…');
    expect(noCheck).toContain('Deleting needs this device');
  });

  it('says when syncing waits for Wi-Fi', () => {
    expect(render({...ready, syncHeld: true})).toContain('waiting for Wi-Fi');
    expect(render({...signedOut, phase: 'syncing', workspace: 'Engines', syncHeld: true})).toContain('Waiting for Wi-Fi');
  });

  it('says when syncing waits for power, and reads the device settings', () => {
    expect(render({...ready, syncHeld: true, syncHeldFor: 'power'})).toContain('waiting for power');
    expect(render({...signedOut, phase: 'syncing', workspace: 'Engines', syncHeld: true, syncHeldFor: 'power'})).toContain('Waiting for power');
    const read = statusFromApi({phase: 'ready', sync_held: true, sync_held_for: 'power', remind_no_backup: false, default_owner_name: 'Ada Lovelace'});
    expect(read).toMatchObject({syncHeldFor: 'power', remindNoBackup: false, defaultOwnerName: 'Ada Lovelace'});
    // Unknown holds read as none; the reminder is on unless turned off.
    expect(statusFromApi({sync_held_for: 'tide'})).toMatchObject({syncHeldFor: null, remindNoBackup: true, defaultOwnerName: null});
    // Whether the backup key is in iCloud Keychain: only a boolean counts.
    expect(statusFromApi({phase: 'local', key_sharing: true}).keySharing).toBe(true);
    expect(statusFromApi({phase: 'local', key_sharing: false}).keySharing).toBe(false);
    expect(statusFromApi({phase: 'local', key_sharing: 'yes'}).keySharing).toBeNull();
    expect(statusFromApi({phase: 'local'}).keySharing).toBeNull();
  });

  it('says before a delete when the last backup was made, that backups stay, and what restoring then needs', () => {
    const backedUp = {workspaces: [{...notebook, lastBackupAt: '2026-12-20T09:00:00Z'}], canDelete: true, canExport: true, unavailable: null};
    for (const html of [render(localOpen, {locals: backedUp, confirmingDelete: 'l1'}), render(signedOut, {locals: backedUp, confirmingDelete: 'l1'}), render({...localOpen, workspace: null}, {locals: backedUp, confirmingDelete: 'l1'})]) {
      expect(html).toMatch(/This cannot be undone\. Its backups stay where they were saved; the last was made [^.]*Dec 20, 2026[^.]*\. To restore one, you will need its recovery key\./);
      expect(html).not.toContain('no backup');
    }
    // The open workspace's own automatic backup counts too, when the list is older.
    const automatic = render({...localOpen, autoBackup: {on: true, folderName: 'Backups', lastBackupAt: '2026-12-24T09:00:00Z', failure: null}}, {locals: backedUp, confirmingDelete: 'l1'});
    expect(automatic).toMatch(/the last was made [^.]*Dec 24, 2026/);
  });

  it('says when the last backup was, in place of that there is none', () => {
    const old = {workspaces: [{...notebook, lastBackupAt: '2026-12-01T09:00:00Z'}], canDelete: true, canExport: true, unavailable: null};
    const html = render(localOpen, {locals: old, backupReminder: true});
    expect(html).toMatch(/The last backup of this workspace is from [^<]*Dec 1, 2026/);
    expect(html).toContain('Whatever changed since then lives only on this device');
    expect(html).not.toContain('The app knows of no backup of this workspace');
  });

  it('says which recovery key the last backup needs when it was made under an earlier one', () => {
    const earlier = {workspaces: [{...notebook, lastBackupAt: '2026-12-20T09:00:00Z', lastBackupEarlierKey: true}], canDelete: true, canExport: true, unavailable: null};
    for (const html of [render(localOpen, {locals: earlier, confirmingDelete: 'l1'}), render(signedOut, {locals: earlier, confirmingDelete: 'l1'}), render({...localOpen, workspace: null}, {locals: earlier, confirmingDelete: 'l1'})]) {
      expect(html).toMatch(/the last was made [^.]*Dec 20, 2026[^.]*, and it needs the recovery key you had when it was made, not your current one\./);
      expect(html).not.toContain('its recovery key');
    }
    const html = render(localOpen, {locals: earlier, backupReminder: true});
    expect(html).toContain('Your current recovery key does not open the last backup of this workspace');
    expect(html).toMatch(/It was made [^<]*Dec 20, 2026[^<]* and needs the recovery key you had then\./);
    // A newer automatic backup is under the current key.
    const newer = render({...localOpen, autoBackup: {on: true, folderName: 'Backups', lastBackupAt: '2026-12-24T09:00:00Z', failure: null}}, {locals: earlier, confirmingDelete: 'l1'});
    expect(newer).toContain('its recovery key');
    expect(newer).not.toContain('your current one');
  });

  it('reads when the last backup was made', () => {
    const listed = localListFromApi({workspaces: [{id: 'l1', name: 'Notebook', last_backup_at: '2026-12-20T09:00:00Z'}, {id: 'l2', name: 'Other', last_backup_at: 7}]});
    expect(listed.workspaces.map(item => item.lastBackupAt)).toEqual(['2026-12-20T09:00:00Z', null]);
    expect(listed.workspaces.map(item => item.lastBackupEarlierKey)).toEqual([false, false]);
    expect(localListFromApi({workspaces: [{id: 'l1', name: 'N', last_backup_earlier_key: true}, {id: 'l2', name: 'O', last_backup_earlier_key: 'yes'}]}).workspaces.map(item => item.lastBackupEarlierKey)).toEqual([true, false]);
  });

  it('reminds there is no backup when a local workspace opens', () => {
    expect(render(localOpen, {backupReminder: true})).toContain('The app knows of no backup of this workspace');
    expect(render(localOpen, {backupReminder: false})).not.toContain('The app knows of no backup of this workspace');
  });

  it('reads and drives local workspaces through the shell', async () => {
    const list = localListFromApi({workspaces: [{id: 'l1', name: 'Notebook', owner_name: 'Ada', created_at: '2026-12-01T09:00:00Z', opened_at: null}, {id: 7}], can_delete: true, unavailable: null});
    expect(list).toEqual({workspaces: [{...notebook, openedAt: null, lastBackupAt: null, lastBackupEarlierKey: false}], canDelete: true, canExport: false, unavailable: null});
    const fetcher = respond(200, {phase: 'local', workspace: 'Notebook', local_id: 'l1', suggested_address: 'https://limiara.example/workspaces/w1'});
    const client = createDeviceSessionClient(fetcher);
    const status = await client.createLocal('Notebook', 'Ada');
    expect(status).toMatchObject({phase: 'local', localId: 'l1', suggestedAddress: 'https://limiara.example/workspaces/w1'});
    expect(fetcher).toHaveBeenCalledWith('/api/device/local', expect.objectContaining({method: 'POST', body: JSON.stringify({name: 'Notebook', owner_name: 'Ada'})}));
    await client.openLocal('l1');
    expect(fetcher).toHaveBeenCalledWith('/api/device/local/l1', expect.objectContaining({method: 'POST'}));
    await client.deleteLocal('a/b');
    expect(fetcher).toHaveBeenCalledWith('/api/device/local/a%2Fb', expect.objectContaining({method: 'DELETE'}));
    await expect(createDeviceSessionClient(respond(403, {code: 'device.owner_check_declined', detail: 'kept'})).deleteLocal('l1'))
      .rejects.toEqual(new DeviceSessionError('device.owner_check_declined', 'kept'));
  });

  it('exports and restores backups through the shell', async () => {
    expect(localListFromApi({workspaces: [], can_delete: true, can_export: true, unavailable: null}).canExport).toBe(true);
    const shared = respond(200, {outcome: 'shared', detail: null, recovery_key: 'ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789'});
    expect(await createDeviceSessionClient(shared).exportBackup()).toEqual({outcome: 'shared', detail: null, recoveryKey: 'ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789'});
    expect(shared).toHaveBeenCalledWith('/api/device/local/backup', expect.objectContaining({method: 'POST'}));
    const odd = respond(200, {outcome: 'exploded'});
    expect(await createDeviceSessionClient(odd).exportReadable()).toEqual({outcome: 'unavailable', detail: null, recoveryKey: null});
    expect(odd).toHaveBeenCalledWith('/api/device/local/export', expect.objectContaining({method: 'POST'}));
    const key = respond(200, {recovery_key: 'K'});
    expect(await createDeviceSessionClient(key).newRecoveryKey()).toBe('K');
    expect(key).toHaveBeenCalledWith('/api/device/local/recovery-key', expect.objectContaining({method: 'POST'}));
    await expect(createDeviceSessionClient(respond(200, {})).newRecoveryKey()).rejects.toBeInstanceOf(DeviceSessionError);

    const restored = respond(200, {restored: {id: 'l1', name: 'Notebook', features_off: ['Themes', 7, '']}});
    const client = createDeviceSessionClient(restored);
    expect(await client.restoreBackup()).toEqual({id: 'l1', name: 'Notebook', featuresOff: ['Themes']});
    expect(await createDeviceSessionClient(respond(200, {restored: {id: 'l1', name: 'Notebook'}})).restoreBackup()).toEqual({id: 'l1', name: 'Notebook', featuresOff: []});
    expect(restored).toHaveBeenLastCalledWith('/api/device/local/restore', expect.objectContaining({method: 'POST', body: '{}'}));
    await client.restoreBackup('K', true);
    expect(restored).toHaveBeenLastCalledWith('/api/device/local/restore', expect.objectContaining({body: JSON.stringify({recovery_key: 'K', retry: true})}));
    expect(await createDeviceSessionClient(respond(200, {restored: null})).restoreBackup()).toBeNull();
    await client.forgetPickedBackup();
    expect(restored).toHaveBeenLastCalledWith('/api/device/local/restore', expect.objectContaining({method: 'DELETE'}));
    await expect(createDeviceSessionClient(respond(422, {code: 'local.recovery_key_needed', detail: 'enter it'})).restoreBackup())
      .rejects.toEqual(new DeviceSessionError('local.recovery_key_needed', 'enter it'));
  });

  it('chooses and changes a local workspace’s plugins through the shell', async () => {
    const created = respond(200, {phase: 'local', local_id: 'l1'});
    await createDeviceSessionClient(created).createLocal('Tuga', 'Ada', ['platform.sales']);
    expect(created).toHaveBeenCalledWith('/api/device/local', expect.objectContaining({body: JSON.stringify({name: 'Tuga', owner_name: 'Ada', plugins: ['platform.sales']})}));
    const listed = respond(200, {plugins: [{id: 'platform.sales', name: 'Sales', description: 'Leads.', enabled: true}, {name: 'no id'}], open: true});
    const client = createDeviceSessionClient(listed);
    expect(await client.localPlugins()).toEqual({plugins: [{id: 'platform.sales', name: 'Sales', description: 'Leads.', enabled: true}], open: true});
    const translated = createDeviceSessionClient(respond(200, {plugins: [{id: 'platform.sales', name: 'Sales', description: 'Leads.', descriptions: {pt: 'Potenciais clientes.', fr: 7}, enabled: true}], open: true}));
    const [sales] = (await translated.localPlugins()).plugins;
    expect(sales.descriptions).toEqual({pt: 'Potenciais clientes.'});
    expect(['pt-PT', 'pt', 'en'].map(language => pluginDescription(sales, language))).toEqual(['Potenciais clientes.', 'Potenciais clientes.', 'Leads.']);
    await client.setLocalPlugins({'platform.sales': false});
    expect(listed).toHaveBeenCalledWith('/api/device/local/plugins', expect.objectContaining({method: 'PUT', body: JSON.stringify({enabled: {'platform.sales': false}})}));
  });
});
