import React, {useState, type FormEvent} from 'react';
import {Alert, Button} from '../components/ui';
import {DeviceSessionError, type AutoBackupStatus, type DeviceSessionClient, type ExportOutcome, type RestoredWorkspace} from './session';
import {formatLocale} from '../i18n/format';

/** What the backup panel and the restore flow ask of the device (ADR 0024, "Export to Files and backup to a folder"). */
export type BackupActions = Pick<DeviceSessionClient, 'exportBackup' | 'exportReadable' | 'newRecoveryKey' | 'restoreBackup' | 'forgetPickedBackup' | 'chooseBackupFolder' | 'stopBackups' | 'shareBackupKey' | 'unshareBackupKey'>;

function when(value: string): string {
  return new Date(value).toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'});
}

/** The folder, in quotes, or a plain name when the device gave none. */
const folderOf = (status: AutoBackupStatus) => status.folderName ? `“${status.folderName}”` : 'the chosen folder';

/** The bar's line about automatic backups, or nothing while they are off and nothing failed. */
export function autoBackupSummary(status: AutoBackupStatus | null): string | undefined {
  if (!status?.on) return undefined;
  return status.lastBackupAt ? `backed up ${when(status.lastBackupAt)}` : 'not backed up yet';
}

/** Why the last automatic backup failed, in the member's words; nothing when it did not. */
export function autoBackupProblem(status: AutoBackupStatus | null): string | undefined {
  const failure = status?.failure;
  if (!status || !failure) return undefined;
  switch (failure.code) {
    case 'backup.folder_gone': return `Automatic backups are off: the folder ${folderOf(status)} can no longer be reached. Choose a folder again in Backups.`;
    case 'backup.folder_refused': return `Automatic backups are off: the folder ${folderOf(status)} refused the backup. Choose a folder again in Backups.`;
    case 'backup.no_backup_key': return 'The last automatic backup was not made: this workspace has no backup key. Make a new recovery key in Backups.';
    default: return failure.stopped
      ? 'Automatic backups are off: the last one failed. Choose a folder again in Backups.'
      : `The last automatic backup failed ${when(failure.at)}. The app tries again the next time.`;
  }
}

const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1) + (text.endsWith('.') ? '' : '.');

/** The member's words for what the device refused. */
export function backupMessage(reason: unknown): string {
  if (!(reason instanceof DeviceSessionError)) return 'The app could not do that. Try again.';
  switch (reason.code) {
    case 'device.owner_check_declined': return 'Nothing was done: the device’s owner check did not pass.';
    case 'device.owner_check_unavailable': return 'This needs this device’s owner check. Set a passcode in the device’s settings, then try again.';
    case 'device.files_unavailable': return 'This device cannot save or open files from the app.';
    case 'device.no_backup_picked': return 'Pick the backup file again.';
    case 'local.not_open': return 'Open the workspace first.';
    case 'local.busy': return 'Close the workspace that is open first.';
    case 'local.recovery_key_needed': return 'Enter the recovery key that was shown when this backup’s key was made.';
    case 'local.recovery_key_invalid': return 'That is not a recovery key. It has 32 letters and digits, in eight groups of four.';
    case 'local.backup_unreadable': return 'The recovery key is wrong, or the file is not a backup.';
    case 'local.backup_too_new': return 'A newer version of the app made this backup. Update the app, then restore it.';
    case 'local.recovery_key_first': return 'Make this workspace’s recovery key first, then back it up.';
    case 'local.backup_already_here': return 'This workspace is already on this device. Delete it first, then restore the backup.';
    case 'local.key_sharing_unavailable': return 'This device cannot keep keys in iCloud Keychain.';
    default: return sentence(reason.message);
  }
}

/** What the export sheet did, in the member's words. */
export function outcomeMessage(what: 'backup' | 'export', outcome: ExportOutcome): string {
  const noun = what === 'backup' ? 'The backup' : 'The export';
  switch (outcome.outcome) {
    case 'shared': return `${noun} was saved.`;
    case 'cancelled': return 'Nothing was saved, and the app kept no copy.';
    case 'unavailable': return `${noun} was not saved${outcome.detail ? `: ${outcome.detail}` : ''}. The app kept no copy.`;
  }
}

/** A recovery key, shown once, until the member says it is kept. It is held only in this screen's memory. */
export function RecoveryKeyNotice({recoveryKey, onKept}: {recoveryKey: string; onKept: () => void}) {
  return <Alert variant="warning" title="Write down this recovery key">
    <p>It is shown only now. You need it to restore this workspace’s backups on another device, or here after deleting the workspace. Keep it somewhere other than the backups: anyone with both can read them.</p>
    <p className="device-backup__key"><code aria-label="Recovery key">{recoveryKey}</code></p>
    <Button size="small" onClick={onKept}>I have kept it</Button>
  </Alert>;
}

type Confirming = 'readable' | 'new_key' | 'first_key' | 'share_key' | null;

/** Refusals that come before any folder is asked for, so nothing changed. */
const refusedFirst = new Set(['local.recovery_key_first', 'local.not_open', 'device.owner_check_declined', 'device.owner_check_unavailable', 'device.files_unavailable']);

/** What waits for the first recovery key to be kept. */
type AfterKey = 'export' | 'folder' | 'share' | null;

/**
 * The open local workspace's backups: automatic backups to a folder, an encrypted backup, the records as
 * spreadsheets, and a new recovery key. Each but turning automatic backups off asks for the device's owner
 * check; the system's own sheets let the member choose where files go.
 */
export function LocalBackups({actions, canAsk, autoBackup, onAutoBackupChanged, keySharing, onKeySharingChanged, onDone, onKeyShown}: {
  actions: BackupActions;
  canAsk: boolean;
  /** The workspace's automatic backups, as the device last said. */
  autoBackup?: AutoBackupStatus | null;
  /** Told after automatic backups were turned on, changed or off, so the bar reads them again. */
  onAutoBackupChanged?: () => void;
  /** Whether the backup key is in iCloud Keychain; null or absent where the device cannot keep it there. */
  keySharing?: boolean | null;
  /** Told after the backup key was put in iCloud Keychain or removed, so the screen reads it again. */
  onKeySharingChanged?: () => void;
  onDone: () => void;
  /**
   * Told as soon as a recovery key is being made, and again once the member has kept it (or making it failed),
   * so the rest of the screen waits and this panel cannot be closed with the key in flight.
   */
  onKeyShown?: (shown: boolean) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string>();
  const [error, setError] = useState<string>();
  const [recoveryKey, setRecoveryKey] = useState<string>();
  const [afterKey, setAfterKey] = useState<AfterKey>(null);
  const [firstKeyFor, setFirstKeyFor] = useState<AfterKey>(null);
  const [confirming, setConfirming] = useState<Confirming>(null);

  const showKey = (key: string) => {
    setRecoveryKey(key);
    onKeyShown?.(true);
  };
  const act = async (action: () => Promise<void>, firstKeyThen: AfterKey = 'export') => {
    setBusy(true);
    setMessage(undefined);
    setError(undefined);
    setConfirming(null);
    try {
      await action();
    } catch (reason) {
      if (reason instanceof DeviceSessionError && reason.code === 'local.recovery_key_first') {
        setFirstKeyFor(firstKeyThen);
        setConfirming('first_key');
      } else setError(backupMessage(reason));
    } finally {
      setBusy(false);
    }
  };
  const exportBackup = () => act(async () => {
    const outcome = await actions.exportBackup();
    setMessage(outcomeMessage('backup', outcome));
    if (outcome.recoveryKey) showKey(outcome.recoveryKey);
  });
  const exportReadable = () => act(async () => setMessage(outcomeMessage('export', await actions.exportReadable())));
  const chooseFolder = () => act(async () => {
    try {
      const chosen = await actions.chooseBackupFolder();
      if (chosen.outcome === 'chosen') {
        setMessage(chosen.autoBackup.failure
          ? undefined
          : `Backed up to ${folderOf(chosen.autoBackup)}. Later backups go there too.`);
      } else setMessage('No folder was chosen.');
      onAutoBackupChanged?.();
    } catch (reason) {
      // Refused after the folder was chosen, the folder may be set already.
      if (!(reason instanceof DeviceSessionError) || !refusedFirst.has(reason.code)) onAutoBackupChanged?.();
      throw reason;
    }
  }, 'folder');
  const shareKey = () => act(async () => {
    try {
      await actions.shareBackupKey();
      setMessage('The backup key is kept in iCloud Keychain. Keep the recovery key all the same: without iCloud Keychain, it is the only way to restore these backups elsewhere.');
    } finally {
      onKeySharingChanged?.();
    }
  }, 'share');
  const unshareKey = () => act(async () => {
    try {
      await actions.unshareBackupKey();
      setMessage('The backup key was removed from iCloud Keychain. Your other devices need the recovery key to restore these backups.');
    } finally {
      onKeySharingChanged?.();
    }
  });
  const stopAutomatic = () => act(async () => {
    await actions.stopBackups();
    setMessage('Automatic backups are off. The backups already in the folder stay.');
    onAutoBackupChanged?.();
  });
  // The shell stores the key before answering it, so from the request on the
  // panel must stay until the key is shown and kept.
  const makeKey = async () => {
    onKeyShown?.(true);
    try {
      setRecoveryKey(await actions.newRecoveryKey());
    } catch (reason) {
      onKeyShown?.(false);
      throw reason;
    }
  };
  const newKey = () => act(async () => {
    await makeKey();
    setMessage('Later backups use the new recovery key. Earlier backups still need the old one.');
  });
  const firstKey = () => {
    const then = firstKeyFor;
    return act(async () => {
      await makeKey();
      setAfterKey(then);
    });
  };
  const kept = () => {
    setRecoveryKey(undefined);
    onKeyShown?.(false);
    const then = afterKey;
    setAfterKey(null);
    if (then === 'export') void exportBackup();
    else if (then === 'folder') void chooseFolder();
    else if (then === 'share') void shareKey();
  };
  const problem = autoBackupProblem(autoBackup ?? null);

  return <section className="device-bar__backups" aria-labelledby="device-backups-title">
    <h2 id="device-backups-title">Backups</h2>
    <p className="device-gate__hint">A backup is encrypted, and you choose where it goes: Files, iCloud Drive or another app. Restore it from the sign-in screen, on this device or another.</p>
    {!canAsk && <p className="device-gate__hint">Backups need this device’s owner check: Face ID, Touch ID or a passcode.</p>}
    <div className="device-bar__auto-backup" role="group" aria-labelledby="device-auto-backup-title">
      <h3 id="device-auto-backup-title">Automatic backups</h3>
      {autoBackup?.on
        ? <p>On, to {folderOf(autoBackup)}: {autoBackup.lastBackupAt ? `last backed up ${when(autoBackup.lastBackupAt)}` : 'not backed up yet'}. The workspace is backed up when it changed and closes or the app goes to the background, and at least once a day while it stays open. The newest five backups are kept, and nothing else in the folder is touched.</p>
        : <p className="device-gate__hint">Choose a folder, such as one in iCloud Drive, and the workspace is backed up there whenever it changed. The newest five backups are kept.</p>}
      {problem && <p className="device-gate__error" role="alert">{problem}</p>}
    </div>
    {keySharing != null && <div className="device-bar__auto-backup" role="group" aria-labelledby="device-key-sharing-title">
      <h3 id="device-key-sharing-title">iCloud Keychain</h3>
      {keySharing
        ? <p>On: this workspace’s backup key is kept in iCloud Keychain. Where iCloud Keychain is turned on for your Apple Account, your other Apple devices signed in to it restore its backups without the recovery key.</p>
        : <p className="device-gate__hint">Keep this workspace’s backup key in iCloud Keychain. Where iCloud Keychain is turned on for your Apple Account, your other Apple devices signed in to it then restore its backups without the recovery key.</p>}
    </div>}
    {recoveryKey && <RecoveryKeyNotice recoveryKey={recoveryKey} onKept={kept} />}
    {message && <p role="status">{message}</p>}
    {error && <p className="device-gate__error" role="alert">{error}</p>}
    {confirming === 'readable' && <div className="device-bar__confirm" role="group" aria-label="Confirm exporting as spreadsheets">
      <span>The spreadsheets are not encrypted: anyone with the file can read everything in this workspace. They cannot be restored as a workspace. The device asks for Face ID, Touch ID or its passcode first.</span>
      <Button size="small" variant="danger" loading={busy} onClick={() => void exportReadable()}>Export</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>Keep</Button>
    </div>}
    {confirming === 'first_key' && <div className="device-bar__confirm" role="group" aria-label="Make the recovery key">
      <span>Backups of this workspace need a recovery key. The app shows it once: write it down, then {firstKeyFor === 'folder' ? 'choose the folder' : firstKeyFor === 'share' ? 'the key goes to iCloud Keychain' : 'the backup is exported'}. The device asks for Face ID, Touch ID or its passcode first.</span>
      <Button size="small" loading={busy} onClick={() => void firstKey()}>Make the recovery key</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>Not now</Button>
    </div>}
    {confirming === 'share_key' && <div className="device-bar__confirm" role="group" aria-label="Confirm keeping the backup key in iCloud Keychain">
      <span>Anyone who can unlock one of your Apple devices signed in to the same Apple Account can then read this workspace’s backups. The device asks for Face ID, Touch ID or its passcode first.</span>
      <Button size="small" loading={busy} onClick={() => void shareKey()}>Keep it in iCloud Keychain</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>Not now</Button>
    </div>}
    {confirming === 'new_key' && <div className="device-bar__confirm" role="group" aria-label="Confirm making a new recovery key">
      <span>Later backups will need the new recovery key. Earlier backups still need the old one.</span>
      <Button size="small" loading={busy} onClick={() => void newKey()}>Make a new key</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>Keep</Button>
    </div>}
    {!confirming && !recoveryKey && <div className="device-gate__actions">
      {autoBackup?.on
        ? <>
            <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => void chooseFolder()}>Change the folder…</Button>
            <Button size="small" variant="quiet" disabled={busy} onClick={() => void stopAutomatic()}>Turn automatic backups off</Button>
          </>
        : <Button size="small" disabled={busy || !canAsk} onClick={() => void chooseFolder()}>Back up automatically to a folder…</Button>}
      <Button size="small" loading={busy} disabled={!canAsk} onClick={() => void exportBackup()}>Export a backup</Button>
      <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => setConfirming('readable')}>Export as spreadsheets…</Button>
      {keySharing === true && <Button size="small" variant="quiet" disabled={busy} onClick={() => void unshareKey()}>Remove the key from iCloud Keychain</Button>}
      {keySharing === false && <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => setConfirming('share_key')}>Keep the key in iCloud Keychain…</Button>}
      <Button size="small" variant="quiet" disabled={busy || !canAsk} onClick={() => setConfirming('new_key')}>Make a new recovery key…</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={onDone}>Done</Button>
    </div>}
  </section>;
}

const keyCodes = new Set(['local.recovery_key_needed', 'local.recovery_key_invalid', 'local.backup_unreadable']);

/** "Restore from a backup" on the sign-in screen: the device's file picker, then the recovery key if the device has no key for it. */
export function RestoreBackup({actions, disabled, onRestored}: {actions: BackupActions; disabled?: boolean; onRestored: (restored: RestoredWorkspace) => void}) {
  const [busy, setBusy] = useState(false);
  const [needsKey, setNeedsKey] = useState(false);
  const [key, setKey] = useState('');
  const [error, setError] = useState<string>();
  const [message, setMessage] = useState<string>();

  const restore = async (retry: boolean) => {
    setBusy(true);
    setError(undefined);
    setMessage(undefined);
    try {
      const restored = await actions.restoreBackup(retry ? key : undefined, retry);
      setNeedsKey(false);
      setKey('');
      if (restored) {
        setMessage(`Restored “${restored.name}”. Open it from the list.`);
        onRestored(restored);
      }
    } catch (reason) {
      const keyNeeded = reason instanceof DeviceSessionError && keyCodes.has(reason.code);
      // A key can be typed, or typed again; anything else ends the restore.
      setNeedsKey(keyNeeded);
      if (!keyNeeded) setKey('');
      setError(keyNeeded && !retry ? undefined : backupMessage(reason));
    } finally {
      setBusy(false);
    }
  };
  const cancel = () => {
    setNeedsKey(false);
    setKey('');
    setError(undefined);
    void actions.forgetPickedBackup().catch(() => undefined);
  };
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!key.trim()) { setError('Enter the recovery key.'); return; }
    void restore(true);
  };

  return <div className="device-gate__restore">
    {message && <p role="status">{message}</p>}
    {!needsKey && <>
      {error && <p className="device-gate__error" role="alert">{error}</p>}
      <Button variant="secondary" loading={busy} disabled={disabled} onClick={() => void restore(false)}>Restore from a backup</Button>
    </>}
    {needsKey && <form className="device-gate__form" onSubmit={submit} noValidate aria-label="Restore with the recovery key">
      <label htmlFor="device-recovery-key">Recovery key</label>
      <input id="device-recovery-key" name="recovery-key" autoComplete="off" autoCapitalize="characters" spellCheck={false}
        value={key} aria-invalid={error ? true : undefined} aria-describedby={error ? 'device-recovery-key-error device-recovery-key-hint' : 'device-recovery-key-hint'}
        onChange={event => setKey(event.target.value)} />
      <p id="device-recovery-key-hint" className="device-gate__hint">This device has no key for this backup. Enter the recovery key that was shown when the backup’s key was made: eight groups of four letters and digits.</p>
      {error && <p id="device-recovery-key-error" className="device-gate__error" role="alert">{error}</p>}
      <Button type="submit" loading={busy}>Restore</Button>
      <Button variant="quiet" disabled={busy} onClick={cancel}>Cancel</Button>
    </form>}
  </div>;
}
