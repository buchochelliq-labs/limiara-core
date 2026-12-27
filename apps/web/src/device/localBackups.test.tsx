// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {DeviceMenuExit, DeviceMenuSection} from './DeviceMenu';
import {DeviceGate} from './DeviceGate';
import {autoBackupProblem, backupIsDue, lastBackupEarlierKey, lastBackupOf, LocalBackups, RestoreBackup, type BackupActions} from './LocalBackups';
import {autoBackupFromApi, DeviceSessionError, type AutoBackupStatus, type DeviceSessionClient, type DeviceStatus, type LocalWorkspaceList} from './session';

/** Text without the marks and tags that isolate a name inside a message. */
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]|<\/?bdi>/g, '');

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = 'ABCD-EFGH-JKMN-PQRS-TVWX-YZ01-2345-6789';
const signedOut: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};
const localOpen: DeviceStatus = {...signedOut, phase: 'local', workspace: 'Notebook', member: 'Ada', localId: 'l1'};
const off: AutoBackupStatus = {on: false, folderName: null, lastBackupAt: null, failure: null};
const backedUp: AutoBackupStatus = {on: true, folderName: 'Backups', lastBackupAt: '2026-12-07T09:30:00Z', failure: null};
const notebook = {id: 'l1', name: 'Notebook', ownerName: 'Ada', createdAt: '2026-12-01T09:00:00Z', openedAt: null};

function actions(overrides: Partial<BackupActions> = {}): BackupActions & {calls: string[]} {
  const calls: string[] = [];
  return {
    calls,
    // Like the shell: no backup until the workspace's recovery key has been made.
    exportBackup: vi.fn(async () => {
      if (!calls.includes('new_key')) throw new DeviceSessionError('local.recovery_key_first', 'make the recovery key first');
      calls.push('backup');
      return {outcome: 'shared' as const, detail: null, recoveryKey: null};
    }),
    exportReadable: vi.fn(async () => { calls.push('readable'); return {outcome: 'cancelled' as const, detail: null, recoveryKey: null}; }),
    newRecoveryKey: vi.fn(async () => { calls.push('new_key'); return KEY; }),
    restoreBackup: vi.fn(async () => null),
    forgetPickedBackup: vi.fn(async () => undefined),
    chooseBackupFolder: vi.fn(async () => {
      if (!calls.includes('new_key')) throw new DeviceSessionError('local.recovery_key_first', 'make the recovery key first');
      calls.push('folder');
      return {outcome: 'chosen' as const, autoBackup: backedUp};
    }),
    stopBackups: vi.fn(async () => { calls.push('stop'); return off; }),
    shareBackupKey: vi.fn(async () => {
      if (!calls.includes('new_key')) throw new DeviceSessionError('local.recovery_key_first', 'make the recovery key first');
      calls.push('share');
      return true;
    }),
    unshareBackupKey: vi.fn(async () => { calls.push('unshare'); return false; }),
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const button = (text: string) => [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === text);
async function click(text: string) {
  const found = button(text);
  expect(found, `a button “${text}”`).toBeDefined();
  await act(async () => { found?.dispatchEvent(new MouseEvent('click', {bubbles: true})); });
}
async function type(selector: string, value: string) {
  const input = container.querySelector<HTMLInputElement>(selector);
  expect(input).not.toBeNull();
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    setter?.call(input, value);
    input?.dispatchEvent(new Event('input', {bubbles: true}));
  });
}
async function submit(selector: string) {
  await act(async () => { container.querySelector(selector)?.dispatchEvent(new Event('submit', {bubbles: true, cancelable: true})); });
}

describe('a local workspace’s backups', () => {
  it('makes the recovery key before the first backup, and exports once the member has kept it', async () => {
    const device = actions();
    const shown: boolean[] = [];
    await act(async () => root.render(<LocalBackups actions={device} canAsk onDone={() => undefined} onKeyShown={value => shown.push(value)} />));
    await click('Export a backup');
    expect(device.calls).toEqual([]);
    expect(container.textContent).toContain('Backups of this workspace need a recovery key.');
    await click('Make the recovery key');
    expect(device.calls).toEqual(['new_key']);
    expect(container.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);
    expect(shown).toEqual([true]);
    // Nothing else is offered, and no backup leaves the device, while the key is shown.
    expect(button('Export a backup')).toBeUndefined();
    expect(button('Done')).toBeUndefined();
    await click('I have kept it');
    expect(shown).toEqual([true, false]);
    expect(container.textContent).not.toContain(KEY);
    expect(device.calls).toEqual(['new_key', 'backup']);
    expect(container.textContent).toContain('The backup was saved.');
    await click('Export a backup');
    expect(container.textContent).not.toContain(KEY);
    expect(device.calls).toEqual(['new_key', 'backup', 'backup']);
  });

  it('exports nothing when the member does not make the recovery key', async () => {
    const device = actions();
    await act(async () => root.render(<LocalBackups actions={device} canAsk onDone={() => undefined} />));
    await click('Export a backup');
    await click('Not now');
    expect(device.calls).toEqual([]);
    expect(button('Export a backup')).toBeDefined();
  });

  it('asks before exporting readable spreadsheets, and before a new recovery key', async () => {
    const device = actions();
    await act(async () => root.render(<LocalBackups actions={device} canAsk onDone={() => undefined} />));
    await click('Export as spreadsheets…');
    expect(device.calls).toEqual([]);
    expect(container.textContent).toContain('not encrypted');
    await click('Keep');
    expect(device.calls).toEqual([]);
    await click('Export as spreadsheets…');
    await click('Export');
    expect(device.calls).toEqual(['readable']);
    expect(container.textContent).toContain('Nothing was saved, and the app kept no copy.');

    await click('Make a new recovery key…');
    expect(container.textContent).toContain('Earlier backups still need the old one.');
    await click('Make a new key');
    expect(device.calls).toEqual(['readable', 'new_key']);
    expect(container.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);
  });

  it('says why nothing was exported', async () => {
    const device = actions({exportBackup: async () => { throw new DeviceSessionError('device.owner_check_declined', 'nothing was done'); }});
    await act(async () => root.render(<LocalBackups actions={device} canAsk onDone={() => undefined} />));
    await click('Export a backup');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Nothing was done: the device’s owner check did not pass.');
  });

  it('offers no export without the device’s owner check', async () => {
    await act(async () => root.render(<LocalBackups actions={actions()} canAsk={false} onDone={() => undefined} />));
    expect(button('Export a backup')?.disabled).toBe(true);
    expect(button('Back up automatically to a folder…')?.disabled).toBe(true);
    expect(container.textContent).toContain('Backups need this device’s owner check');
  });
});

describe('the backup key in iCloud Keychain', () => {
  it('is offered only where the device can keep it there', async () => {
    await act(async () => root.render(<LocalBackups actions={actions()} canAsk onDone={() => undefined} />));
    expect(container.textContent).not.toContain('iCloud Keychain');
    await act(async () => root.render(<LocalBackups actions={actions()} canAsk keySharing={null} onDone={() => undefined} />));
    expect(container.textContent).not.toContain('iCloud Keychain');
  });

  it('says who can then read the backups, makes the recovery key first, and keeps the key there once it is kept', async () => {
    const device = actions();
    const changed = vi.fn();
    await act(async () => root.render(<LocalBackups actions={device} canAsk keySharing={false} onKeySharingChanged={changed} onDone={() => undefined} />));
    expect(container.textContent).toContain('restore its backups without the recovery key');
    await click('Keep the key in iCloud Keychain…');
    expect(container.textContent).toContain('Anyone who can unlock one of your Apple devices signed in to the same Apple Account can then read this workspace’s backups.');
    expect(device.calls).toEqual([]);
    await click('Keep it in iCloud Keychain');
    // No key yet: the recovery key is made and shown first.
    expect(container.textContent).toContain('write it down, then the key goes to iCloud Keychain');
    await click('Make the recovery key');
    expect(device.calls).toEqual(['new_key']);
    await click('I have kept it');
    expect(device.calls).toEqual(['new_key', 'share']);
    expect(container.textContent).toContain('The backup key is kept in iCloud Keychain. Keep the recovery key all the same');
    expect(changed).toHaveBeenCalledTimes(2);
  });

  it('removes the key from iCloud Keychain without asking first', async () => {
    const device = actions();
    const changed = vi.fn();
    await act(async () => root.render(<LocalBackups actions={device} canAsk keySharing onKeySharingChanged={changed} onDone={() => undefined} />));
    expect(container.textContent).toContain('On: this workspace’s backup key is kept in iCloud Keychain. Where iCloud Keychain is turned on');
    expect(button('Keep the key in iCloud Keychain…')).toBeUndefined();
    await click('Remove the key from iCloud Keychain');
    expect(device.calls).toEqual(['unshare']);
    expect(container.textContent).toContain('Your other devices need the recovery key to restore these backups.');
    expect(changed).toHaveBeenCalledOnce();
  });

  it('says when the device cannot keep it there', async () => {
    const device = actions({shareBackupKey: vi.fn(async () => { throw new DeviceSessionError('local.key_sharing_unavailable', 'no'); })});
    await act(async () => root.render(<LocalBackups actions={device} canAsk keySharing={false} onDone={() => undefined} />));
    await click('Keep the key in iCloud Keychain…');
    await click('Keep it in iCloud Keychain');
    expect(container.textContent).toContain('This device cannot keep keys in iCloud Keychain.');
  });
});

describe('automatic backups to a folder', () => {
  it('makes the recovery key first, then asks for the folder once the member has kept it', async () => {
    const device = actions();
    const changed = vi.fn();
    await act(async () => root.render(<LocalBackups actions={device} canAsk autoBackup={off} onAutoBackupChanged={changed} onDone={() => undefined} />));
    expect(container.textContent).toContain('Choose a folder, such as one in iCloud Drive');
    await click('Back up automatically to a folder…');
    expect(device.calls).toEqual([]);
    expect(container.textContent).toContain('write it down, then choose the folder');
    await click('Make the recovery key');
    expect(container.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);
    // No folder is asked for while the key is on screen.
    expect(device.calls).toEqual(['new_key']);
    await click('I have kept it');
    expect(device.calls).toEqual(['new_key', 'folder']);
    expect(plain(container.textContent)).toContain('Backed up to “Backups”. Later backups go there too.');
    expect(changed).toHaveBeenCalledOnce();
  });

  it('asks for no folder when the member does not make the recovery key', async () => {
    const device = actions();
    await act(async () => root.render(<LocalBackups actions={device} canAsk autoBackup={off} onDone={() => undefined} />));
    await click('Back up automatically to a folder…');
    await click('Not now');
    expect(device.calls).toEqual([]);
  });

  it('shows where backups go, changes the folder and turns them off', async () => {
    const device = actions({
      chooseBackupFolder: vi.fn(async () => ({outcome: 'cancelled' as const, autoBackup: backedUp})),
    });
    const changed = vi.fn();
    await act(async () => root.render(<LocalBackups actions={device} canAsk autoBackup={backedUp} onAutoBackupChanged={changed} onDone={() => undefined} />));
    expect(plain(container.textContent)).toContain('On, to “Backups”: last backed up');
    expect(container.textContent).toContain('The newest five backups are kept, and nothing else in the folder is touched.');
    expect(button('Back up automatically to a folder…')).toBeUndefined();
    await click('Change the folder…');
    expect(container.textContent).toContain('No folder was chosen.');
    await click('Turn automatic backups off');
    expect(device.calls).toEqual(['stop']);
    expect(container.textContent).toContain('Automatic backups are off. The backups already in the folder stay.');
    expect(changed).toHaveBeenCalledTimes(2);
  });

  it('says why the last automatic backup failed, and whether they stopped', () => {
    const failed = (code: string, stopped: boolean): AutoBackupStatus => ({...backedUp, on: !stopped, failure: {at: '2026-12-07T10:00:00Z', code, stopped}});
    expect(plain(autoBackupProblem(failed('backup.folder_gone', true)))).toBe('Automatic backups are off: the folder “Backups” can no longer be reached. Choose a folder again in Backups.');
    expect(autoBackupProblem(failed('backup.folder_refused', true))).toContain('refused the backup');
    expect(autoBackupProblem(failed('backup.no_backup_key', false))).toContain('Make a new recovery key in Backups.');
    expect(autoBackupProblem(failed('backup.failed', false))).toContain('The app tries again the next time.');
    expect(autoBackupProblem(backedUp)).toBeUndefined();
    expect(autoBackupProblem(null)).toBeUndefined();
  });

  it('reads the device’s answer strictly', () => {
    expect(autoBackupFromApi({on: true, folder_name: 'Backups', last_backup_at: '2026-12-07T09:30:00Z', failure: null})).toEqual(backedUp);
    expect(autoBackupFromApi({on: false, failure: {at: '2026-12-07T10:00:00Z', code: 'backup.folder_gone', stopped: true}}))
      .toEqual({on: false, folderName: null, lastBackupAt: null, failure: {at: '2026-12-07T10:00:00Z', code: 'backup.folder_gone', stopped: true}});
    // A failure without its time or code is not shown.
    expect(autoBackupFromApi({on: 'yes', failure: {code: 'backup.failed'}})).toEqual(off);
    expect(autoBackupFromApi(undefined)).toBeNull();
    expect(autoBackupFromApi('on')).toBeNull();
  });
});

describe('restoring a backup on the sign-in screen', () => {
  it('asks for the recovery key when the device has no key, and keeps asking while it is wrong', async () => {
    const restored = vi.fn();
    let tries = 0;
    const device = actions({
      restoreBackup: vi.fn(async (key?: string, retry?: boolean) => {
        tries += 1;
        if (!retry) throw new DeviceSessionError('local.recovery_key_needed', 'enter the recovery key');
        if (key !== KEY) throw new DeviceSessionError('local.backup_unreadable', 'wrong');
        return {id: 'l1', name: 'Notebook', featuresOff: ['Themes']};
      }),
    });
    await act(async () => root.render(<RestoreBackup actions={device} onRestored={restored} />));
    await click('Restore from a backup');
    expect(container.querySelector('#device-recovery-key')).not.toBeNull();
    // Asked for, not refused: no error yet.
    expect(container.querySelector('[role="alert"]')).toBeNull();

    await submit('form');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Enter the recovery key.');
    expect(tries).toBe(1);
    await type('#device-recovery-key', 'WRONG');
    await submit('form');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('The recovery key is wrong, or the file is not a backup.');
    expect(container.querySelector('#device-recovery-key')).not.toBeNull();

    await type('#device-recovery-key', KEY);
    await submit('form');
    expect(device.restoreBackup).toHaveBeenLastCalledWith(KEY, true);
    expect(restored).toHaveBeenCalledWith({id: 'l1', name: 'Notebook', featuresOff: ['Themes']});
    expect(plain(container.textContent)).toContain('Restored “Notebook”. Open it from the list.');
    expect(plain(container.textContent)).toContain('What each device chooses for itself is off: automatic backups, reminders, the question when you arrive and the lock screen. Once the workspace is open, turn them on again in Backups and in Settings.');
    expect(plain(container.textContent)).toContain('This feature is off too: Themes. If you want it, turn it on in Features.');
    expect(container.querySelector('#device-recovery-key')).toBeNull();
    // The field that had focus is gone: focus goes to what came of it.
    expect(document.activeElement).toBe(container.querySelector('[role="status"]'));
  });

  it('forgets the picked backup when the member cancels', async () => {
    const device = actions({restoreBackup: vi.fn(async () => { throw new DeviceSessionError('local.recovery_key_needed', 'enter it'); })});
    await act(async () => root.render(<RestoreBackup actions={device} onRestored={() => undefined} />));
    await click('Restore from a backup');
    await click('Cancel');
    expect(device.forgetPickedBackup).toHaveBeenCalledOnce();
    expect(button('Restore from a backup')).toBeDefined();
  });

  it('ends the restore on any other refusal', async () => {
    const device = actions({restoreBackup: vi.fn(async () => { throw new DeviceSessionError('local.backup_already_here', 'here'); })});
    await act(async () => root.render(<RestoreBackup actions={device} onRestored={() => undefined} />));
    await click('Restore from a backup');
    expect(container.querySelector('#device-recovery-key')).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('This workspace is already on this device. Delete it first, then restore the backup.');
  });
});

describe('restoring a backup of a workspace the device still had', () => {
  it('says the workspace is listed again and reads the list', async () => {
    const found = vi.fn();
    const device = actions({restoreBackup: vi.fn(async () => { throw new DeviceSessionError('local.workspace_found', 'found'); })});
    await act(async () => root.render(<RestoreBackup actions={device} onRestored={() => undefined} onFound={found} />));
    await click('Restore from a backup');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('This workspace was already on this device, but missing from the list. It is listed again, unchanged, with automatic backups and reminders off. Open it, or delete it and then restore the backup with its recovery key.');
    expect(found).toHaveBeenCalledOnce();
  });

  it('says when its files cannot be opened, and that they were left alone', async () => {
    const found = vi.fn();
    const device = actions({restoreBackup: vi.fn(async () => { throw new DeviceSessionError('local.files_unreadable', 'files'); })});
    await act(async () => root.render(<RestoreBackup actions={device} onRestored={() => undefined} onFound={found} />));
    await click('Restore from a backup');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('The backup was not restored: this device has files of this workspace that it cannot open. They were left alone. Restore the backup on another device, and do not delete the app before you have asked for help.');
    expect(found).not.toHaveBeenCalled();
  });
});

describe('backups in the app', () => {
  function client(status: DeviceStatus, list: LocalWorkspaceList): DeviceSessionClient {
    const answer = async () => status;
    return {
      status: answer, signIn: answer, openDemo: answer, signOut: answer, createLocal: answer, openLocal: answer, deleteLocal: answer,
      localWorkspaces: async () => list,
      localPlugins: async () => ({plugins: [], open: false}),
      setLocalPlugins: async () => ({plugins: [], open: true}),
      ...actions(),
    };
  }

  it('offers Backups and restore only where the device has its file sheets', async () => {
    const without: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: false, unavailable: null};
    await act(async () => root.render(<DeviceGate client={client(localOpen, without)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(button('Backups')).toBeUndefined();
    await act(async () => root.render(<DeviceGate key="signed-out" client={client(signedOut, without)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(button('Restore from a backup')).toBeUndefined();

    const able: LocalWorkspaceList = {...without, canExport: true};
    await act(async () => root.render(<DeviceGate key="open" client={client(localOpen, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await click('Backups');
    expect(container.querySelector('#device-backups-title')).not.toBeNull();
    await click('Done');
    expect(container.querySelector('#device-backups-title')).toBeNull();
    await act(async () => root.render(<DeviceGate key="restore" client={client(signedOut, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(button('Restore from a backup')).toBeDefined();
  });

  it('shows the last automatic backup in the bar, and no reminder once they are on', async () => {
    const able: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: true, unavailable: null};
    await act(async () => root.render(<DeviceGate client={client({...localOpen, autoBackup: backedUp}, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(container.querySelector('.device-menu__summary')?.textContent).toMatch(/local workspace, only on this device · backed up /);
    expect(container.textContent).not.toContain('The app knows of no backup of this workspace');

    await act(async () => root.render(<DeviceGate key="off" client={client({...localOpen, autoBackup: off}, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(container.querySelector('.device-menu__summary')?.textContent).not.toContain('backed up');
    expect(container.textContent).toContain('The app knows of no backup of this workspace');

    const gone: AutoBackupStatus = {...off, folderName: 'Backups', failure: {at: '2026-12-07T10:00:00Z', code: 'backup.folder_gone', stopped: true}};
    await act(async () => root.render(<DeviceGate key="gone" client={client({...localOpen, autoBackup: gone}, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    expect(plain(container.querySelector('[role="alert"]')?.textContent)).toBe('Automatic backups are off: the folder “Backups” can no longer be reached. Choose a folder again in Backups.');
  });

  it('reads the bar again once a folder is chosen', async () => {
    const able: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: true, unavailable: null};
    let current: DeviceStatus = {...localOpen, autoBackup: off};
    const device = client(localOpen, able);
    device.status = async () => current;
    device.newRecoveryKey = async () => KEY;
    device.chooseBackupFolder = async () => {
      current = {...localOpen, autoBackup: backedUp};
      return {outcome: 'chosen', autoBackup: backedUp};
    };
    await act(async () => root.render(<DeviceGate client={device}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await click('Backups');
    await click('Back up automatically to a folder…');
    expect(container.querySelector('.device-menu__summary')?.textContent).toContain('backed up');
  });

  it('keeps the workspace open while a recovery key is on screen', async () => {
    const able: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: true, unavailable: null};
    await act(async () => root.render(<DeviceGate client={client(localOpen, able)}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await click('Backups');
    await click('Export a backup');
    await click('Make the recovery key');
    for (const text of ['Close workspace', 'Features', 'Backups', 'Delete this workspace…']) {
      expect(button(text)?.disabled, text).toBe(true);
    }
    await click('I have kept it');
    for (const text of ['Close workspace', 'Features', 'Backups', 'Delete this workspace…']) {
      expect(button(text)?.disabled, text).toBe(false);
    }
  });

  it('keeps the workspace open while the recovery key is being made', async () => {
    const able: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: true, unavailable: null};
    let finish: (outcome: 'key' | 'declined') => void = () => undefined;
    const pending = new Promise<string>((resolve, reject) => {
      finish = outcome => outcome === 'key' ? resolve(KEY) : reject(new DeviceSessionError('device.owner_check_declined', 'nothing was done'));
    });
    const device = {...client(localOpen, able), newRecoveryKey: vi.fn(() => pending)};
    await act(async () => root.render(<DeviceGate client={device}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await click('Backups');
    await click('Make a new recovery key…');
    await click('Make a new key');
    // The owner check and the key are still on their way.
    for (const text of ['Close workspace', 'Features', 'Backups', 'Delete this workspace…']) {
      expect(button(text)?.disabled, text).toBe(true);
    }
    await act(async () => { finish('key'); await pending; });
    expect(container.querySelector('[aria-label="Recovery key"]')?.textContent).toBe(KEY);
  });

  it('lets the workspace close again when making the recovery key fails', async () => {
    const able: LocalWorkspaceList = {workspaces: [notebook], canDelete: true, canExport: true, unavailable: null};
    const device = {...client(localOpen, able), newRecoveryKey: vi.fn(async () => { throw new DeviceSessionError('device.owner_check_declined', 'nothing was done'); })};
    await act(async () => root.render(<DeviceGate client={device}><p>workspace</p><DeviceMenuSection /><DeviceMenuExit /></DeviceGate>));
    await click('Backups');
    await click('Make a new recovery key…');
    await click('Make a new key');
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Nothing was done: the device’s owner check did not pass.');
    for (const text of ['Close workspace', 'Features', 'Backups', 'Delete this workspace…']) {
      expect(button(text)?.disabled, text).toBe(false);
    }
  });
});

describe('when the last backup was made', () => {
  const now = Date.parse('2026-12-25T12:00:00Z');
  const list = (...workspaces: Partial<LocalWorkspaceList['workspaces'][number]>[]): LocalWorkspaceList => ({workspaces: workspaces.map(item => ({...notebook, ...item})), canDelete: true, canExport: true, unavailable: null});
  const automatic = (lastBackupAt: string): DeviceStatus => ({...localOpen, localId: 'open', autoBackup: {...off, lastBackupAt}});

  it('is that of the workspace asked about, whatever the order of the list', () => {
    const locals = list({id: 'other', lastBackupAt: '2026-12-24T09:00:00Z', lastBackupEarlierKey: true}, {id: 'open', lastBackupAt: '2026-12-10T09:00:00Z'}, {id: 'none', lastBackupAt: null});
    const status = {...localOpen, localId: 'open'};
    expect(lastBackupOf('open', status, locals, now)).toBe('2026-12-10T09:00:00Z');
    expect(lastBackupOf('other', status, locals, now)).toBe('2026-12-24T09:00:00Z');
    expect(lastBackupOf('none', status, locals, now)).toBeNull();
    expect(lastBackupOf('gone', status, locals, now)).toBeUndefined();
    expect(['open', 'other', 'none', 'gone'].map(id => lastBackupEarlierKey(id, status, locals, now))).toEqual([false, true, false, false]);
  });

  it('counts the open workspace’s automatic backup for that one only', () => {
    const locals = list({id: 'other', lastBackupAt: '2026-12-10T09:00:00Z', lastBackupEarlierKey: true}, {id: 'open', lastBackupAt: '2026-12-10T09:00:00Z', lastBackupEarlierKey: true});
    const status = automatic('2026-12-24T09:00:00Z');
    expect(lastBackupOf('open', status, locals, now)).toBe('2026-12-24T09:00:00Z');
    expect(lastBackupOf('other', status, locals, now)).toBe('2026-12-10T09:00:00Z');
    expect(lastBackupEarlierKey('open', status, locals, now)).toBe(false);
    expect(lastBackupEarlierKey('other', status, locals, now)).toBe(true);
  });

  it('is never a date still to come', () => {
    expect(lastBackupOf('open', {...localOpen, localId: 'open'}, list({id: 'open', lastBackupAt: '2031-01-01T00:00:00Z'}), now)).toBeNull();
    expect(lastBackupOf('open', automatic('2031-01-01T00:00:00Z'), list({id: 'open', lastBackupAt: '2026-12-20T09:00:00Z'}), now)).toBe('2026-12-20T09:00:00Z');
    expect(lastBackupOf('open', automatic('2026-12-20T09:00:00Z'), list({id: 'open', lastBackupAt: '2031-01-01T00:00:00Z'}), now)).toBe('2026-12-20T09:00:00Z');
  });

  it('is due when there is none, it is a week old, it is still to come or it needs an earlier key', () => {
    expect(backupIsDue(undefined, now)).toBe(false);
    expect(backupIsDue(null, now)).toBe(true);
    expect(backupIsDue('2026-12-24T12:00:00Z', now)).toBe(false);
    expect(backupIsDue('2026-12-18T12:00:00Z', now)).toBe(true);
    expect(backupIsDue('2031-01-01T00:00:00Z', now)).toBe(true);
    expect(backupIsDue('2026-12-24T12:00:00Z', now, true)).toBe(true);
    expect(backupIsDue(undefined, now, true)).toBe(false);
  });
});
