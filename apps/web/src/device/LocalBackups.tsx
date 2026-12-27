import React, {useEffect, useRef, useState, type FormEvent} from 'react';
import {Alert, Button} from '../components/ui';
import {DeviceSessionError, type AutoBackupStatus, type DeviceSessionClient, type DeviceStatus, type LocalWorkspaceList, type ExportOutcome, type RestoredWorkspace} from './session';
import {activeText, useT} from '../i18n';
import {formatLocale} from '../i18n/format';

/** What the backup panel and the restore flow ask of the device (ADR 0024, "Export to Files and backup to a folder"). */
export type BackupActions = Pick<DeviceSessionClient, 'exportBackup' | 'exportReadable' | 'newRecoveryKey' | 'restoreBackup' | 'forgetPickedBackup' | 'chooseBackupFolder' | 'stopBackups' | 'shareBackupKey' | 'unshareBackupKey'>;

function when(value: string): string {
  return new Date(value).toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'});
}

/** The folder's name for a message, or that the device gave none. */
const folderOf = (status: AutoBackupStatus) => ({named: status.folderName ? 'yes' : 'no', folder: status.folderName ?? ''});

/** The bar's line about automatic backups, or nothing while they are off and nothing failed. */
export function autoBackupSummary(status: AutoBackupStatus | null): string | undefined {
  if (!status?.on) return undefined;
  return status.lastBackupAt ? activeText('device.backup.summary', {when: when(status.lastBackupAt)}) : activeText('device.backup.summary_none');
}

/** Why the last automatic backup failed, in the member's words; nothing when it did not. */
export function autoBackupProblem(status: AutoBackupStatus | null): string | undefined {
  const failure = status?.failure;
  if (!status || !failure) return undefined;
  switch (failure.code) {
    case 'backup.folder_gone': return activeText('device.backup.folder_gone', folderOf(status));
    case 'backup.folder_refused': return activeText('device.backup.folder_refused', folderOf(status));
    case 'backup.no_backup_key': return activeText('device.backup.no_key');
    default: return failure.stopped
      ? activeText('device.backup.stopped')
      : activeText('device.backup.last_failed', {when: when(failure.at)});
  }
}

/** A stored date, or nothing: one still to come was kept while the device's clock was wrong, and is no backup's. */
const past = (value: string | null | undefined, now: number): string | null => value && Date.parse(value) <= now ? value : null;

type LastBackup = {at: string; earlierKey: boolean};

function lastBackup(id: string | null, status: DeviceStatus, locals: LocalWorkspaceList | undefined, now: number): LastBackup | null | undefined {
  const listed = locals?.workspaces.find(local => local.id === id);
  const kept = past(listed?.lastBackupAt, now);
  // The open workspace's own status is read more often than the list, and its
  // automatic backups are made under the current key.
  const automatic = status.localId === id ? past(status.autoBackup?.lastBackupAt, now) : null;
  if (automatic && (!kept || Date.parse(automatic) > Date.parse(kept))) return {at: automatic, earlierKey: false};
  if (kept) return {at: kept, earlierKey: listed?.lastBackupEarlierKey === true};
  return listed ? null : undefined;
}

/**
 * When the last backup of a local workspace was made, by hand or on its own,
 * as far as the device knows: null when it knows of none, and undefined
 * while it has not said.
 */
export function lastBackupOf(id: string | null, status: DeviceStatus, locals: LocalWorkspaceList | undefined, now = Date.now()): string | null | undefined {
  const last = lastBackup(id, status, locals, now);
  return last && last.at;
}

/** Whether that backup needs an earlier recovery key than the workspace's current one. */
export function lastBackupEarlierKey(id: string | null, status: DeviceStatus, locals: LocalWorkspaceList | undefined, now = Date.now()): boolean {
  return lastBackup(id, status, locals, now)?.earlierKey === true;
}

/** A backup this old no longer stands for the workspace: the reminder says when it was made. */
const RECENT_BACKUP_MS = 7 * 24 * 60 * 60 * 1000;

/**
 * Whether to remind the member about backups: there is none, the last one is
 * a week old or dated ahead of the clock, or it needs an earlier recovery
 * key. Nothing is claimed until the device has said.
 */
export function backupIsDue(last: string | null | undefined, now = Date.now(), earlierKey = false): boolean {
  if (last === undefined) return false;
  if (last === null || earlierKey) return true;
  const age = now - Date.parse(last);
  return age < 0 || age >= RECENT_BACKUP_MS;
}

const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1) + (text.endsWith('.') ? '' : '.');

/** The member's words for what the device refused. */
export function backupMessage(reason: unknown): string {
  if (!(reason instanceof DeviceSessionError)) return activeText('device.error.generic');
  switch (reason.code) {
    case 'device.owner_check_declined': return activeText('device.backup.error.owner_declined');
    case 'device.owner_check_unavailable': return activeText('device.backup.error.owner_unavailable');
    case 'device.files_unavailable': return activeText('device.backup.error.files');
    case 'device.no_backup_picked': return activeText('device.backup.error.pick_again');
    case 'local.not_open': return activeText('device.backup.error.not_open');
    case 'local.busy': return activeText('device.backup.error.busy');
    case 'local.recovery_key_needed': return activeText('device.backup.error.key_needed');
    case 'local.recovery_key_invalid': return activeText('device.backup.error.key_invalid');
    case 'local.backup_unreadable': return activeText('device.backup.error.unreadable');
    case 'local.backup_too_new': return activeText('device.backup.error.too_new');
    case 'local.recovery_key_first': return activeText('device.backup.error.key_first');
    case 'local.backup_already_here': return activeText('device.backup.error.already_here');
    case 'local.workspace_found': return activeText('device.backup.error.found');
    case 'local.files_unreadable': return activeText('device.backup.error.files_unreadable');
    case 'local.key_sharing_unavailable': return activeText('device.backup.error.keychain');
    default: return sentence(reason.message);
  }
}

/** What the export sheet did, in the member's words. */
export function outcomeMessage(what: 'backup' | 'export', outcome: ExportOutcome): string {
  switch (outcome.outcome) {
    case 'shared': return activeText('device.backup.saved', {what});
    case 'cancelled': return activeText('device.backup.cancelled');
    case 'unavailable': return outcome.detail ? activeText('device.backup.not_saved_detail', {what, detail: outcome.detail}) : activeText('device.backup.not_saved', {what});
  }
}

/** A recovery key, shown once, until the member says it is kept. It is held only in this screen's memory. */
export function RecoveryKeyNotice({recoveryKey, onKept}: {recoveryKey: string; onKept: () => void}) {
  const t = useT();
  return <Alert variant="warning" title={t('device.backup.key.title')}>
    <p>{t('device.backup.key.warning')}</p>
    <p className="device-backup__key"><code aria-label={t('device.backup.key.label')}>{recoveryKey}</code></p>
    <Button size="small" onClick={onKept}>{t('device.backup.key.kept')}</Button>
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
export function LocalBackups({actions, canAsk, autoBackup, onAutoBackupChanged, onBackedUp, keySharing, onKeySharingChanged, onDone, onKeyShown}: {
  actions: BackupActions;
  canAsk: boolean;
  /** The workspace's automatic backups, as the device last said. */
  autoBackup?: AutoBackupStatus | null;
  /** Told after automatic backups were turned on, changed or off, so the bar reads them again. */
  onAutoBackupChanged?: () => void;
  /** Told after a backup was exported or the recovery key replaced, so the screen reads when the last one was made and which key it needs. */
  onBackedUp?: () => void;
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
  const t = useT();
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
    onBackedUp?.();
    if (outcome.recoveryKey) showKey(outcome.recoveryKey);
  });
  const exportReadable = () => act(async () => setMessage(outcomeMessage('export', await actions.exportReadable())));
  const chooseFolder = () => act(async () => {
    try {
      const chosen = await actions.chooseBackupFolder();
      if (chosen.outcome === 'chosen') {
        setMessage(chosen.autoBackup.failure
          ? undefined
          : t('device.backup.folder_set', folderOf(chosen.autoBackup)));
      } else setMessage(t('device.backup.no_folder'));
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
      setMessage(t('device.backup.keychain.shared'));
    } finally {
      onKeySharingChanged?.();
    }
  }, 'share');
  const unshareKey = () => act(async () => {
    try {
      await actions.unshareBackupKey();
      setMessage(t('device.backup.keychain.removed'));
    } finally {
      onKeySharingChanged?.();
    }
  });
  const stopAutomatic = () => act(async () => {
    await actions.stopBackups();
    setMessage(t('device.backup.automatic.stopped'));
    onAutoBackupChanged?.();
  });
  // The shell stores the key before answering it, so from the request on the
  // panel must stay until the key is shown and kept.
  const makeKey = async () => {
    onKeyShown?.(true);
    try {
      setRecoveryKey(await actions.newRecoveryKey());
      onBackedUp?.();
    } catch (reason) {
      onKeyShown?.(false);
      throw reason;
    }
  };
  const newKey = () => act(async () => {
    await makeKey();
    setMessage(t('device.backup.key.new_made'));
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
    <h2 id="device-backups-title">{t('device.bar.backups')}</h2>
    <p className="device-gate__hint">{t('device.backup.intro')}</p>
    {!canAsk && <p className="device-gate__hint">{t('device.backup.needs_owner_check')}</p>}
    <div className="device-bar__auto-backup" role="group" aria-labelledby="device-auto-backup-title">
      <h3 id="device-auto-backup-title">{t('device.backup.automatic.title')}</h3>
      {autoBackup?.on
        ? <p>{autoBackup.lastBackupAt
            ? t('device.backup.automatic.on', {...folderOf(autoBackup), when: when(autoBackup.lastBackupAt)})
            : t('device.backup.automatic.on_none_yet', folderOf(autoBackup))} {t('device.backup.automatic.how')}</p>
        : <p className="device-gate__hint">{t('device.backup.automatic.off')}</p>}
      {problem && <p className="device-gate__error" role="alert">{problem}</p>}
    </div>
    {keySharing != null && <div className="device-bar__auto-backup" role="group" aria-labelledby="device-key-sharing-title">
      <h3 id="device-key-sharing-title">{t('device.backup.keychain.title')}</h3>
      {keySharing
        ? <p>{t('device.backup.keychain.on')}</p>
        : <p className="device-gate__hint">{t('device.backup.keychain.off')}</p>}
    </div>}
    {recoveryKey && <RecoveryKeyNotice recoveryKey={recoveryKey} onKept={kept} />}
    {message && <p role="status">{message}</p>}
    {error && <p className="device-gate__error" role="alert">{error}</p>}
    {confirming === 'readable' && <div className="device-bar__confirm" role="group" aria-label={t('device.backup.readable.confirm_label')}>
      <span>{t('device.backup.readable.confirm')}</span>
      <Button size="small" variant="danger" loading={busy} onClick={() => void exportReadable()}>{t('device.backup.readable.export')}</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>{t('common.keep')}</Button>
    </div>}
    {confirming === 'first_key' && <div className="device-bar__confirm" role="group" aria-label={t('device.backup.first_key.make')}>
      <span>{t('device.backup.first_key.confirm', {then: firstKeyFor ?? 'export'})}</span>
      <Button size="small" loading={busy} onClick={() => void firstKey()}>{t('device.backup.first_key.make')}</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>{t('device.backup.not_now')}</Button>
    </div>}
    {confirming === 'share_key' && <div className="device-bar__confirm" role="group" aria-label={t('device.backup.keychain.confirm_label')}>
      <span>{t('device.backup.keychain.confirm')}</span>
      <Button size="small" loading={busy} onClick={() => void shareKey()}>{t('device.backup.keychain.keep')}</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>{t('device.backup.not_now')}</Button>
    </div>}
    {confirming === 'new_key' && <div className="device-bar__confirm" role="group" aria-label={t('device.backup.new_key.confirm_label')}>
      <span>{t('device.backup.new_key.confirm')}</span>
      <Button size="small" loading={busy} onClick={() => void newKey()}>{t('device.backup.new_key.make')}</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={() => setConfirming(null)}>{t('common.keep')}</Button>
    </div>}
    {!confirming && !recoveryKey && <div className="device-gate__actions">
      {autoBackup?.on
        ? <>
            <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => void chooseFolder()}>{t('device.backup.change_folder')}</Button>
            <Button size="small" variant="quiet" disabled={busy} onClick={() => void stopAutomatic()}>{t('device.backup.turn_off')}</Button>
          </>
        : <Button size="small" disabled={busy || !canAsk} onClick={() => void chooseFolder()}>{t('device.backup.turn_on')}</Button>}
      <Button size="small" loading={busy} disabled={!canAsk} onClick={() => void exportBackup()}>{t('device.backup.export')}</Button>
      <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => setConfirming('readable')}>{t('device.backup.export_readable')}</Button>
      {keySharing === true && <Button size="small" variant="quiet" disabled={busy} onClick={() => void unshareKey()}>{t('device.backup.keychain.remove')}</Button>}
      {keySharing === false && <Button size="small" variant="secondary" disabled={busy || !canAsk} onClick={() => setConfirming('share_key')}>{t('device.backup.keychain.keep_key')}</Button>}
      <Button size="small" variant="quiet" disabled={busy || !canAsk} onClick={() => setConfirming('new_key')}>{t('device.backup.new_key.ask')}</Button>
      <Button size="small" variant="secondary" disabled={busy} onClick={onDone}>{t('common.done')}</Button>
    </div>}
  </section>;
}

const keyCodes = new Set(['local.recovery_key_needed', 'local.recovery_key_invalid', 'local.backup_unreadable']);

/** "Restore from a backup" on the sign-in screen: the device's file picker, then the recovery key if the device has no key for it. */
export function RestoreBackup({actions, disabled, onRestored, onFound}: {actions: BackupActions; disabled?: boolean; onRestored: (restored: RestoredWorkspace) => void; onFound?: () => void}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const [needsKey, setNeedsKey] = useState(false);
  const [key, setKey] = useState('');
  const [error, setError] = useState<string>();
  const [message, setMessage] = useState<string>();
  const [featuresOff, setFeaturesOff] = useState<string[]>([]);
  const outcome = useRef<HTMLDivElement>(null);
  const [keyUsed, setKeyUsed] = useState(false);
  // The form the member typed the key in is gone, so focus goes to what came of it.
  useEffect(() => { if (message && keyUsed) outcome.current?.focus(); }, [message, keyUsed]);

  const restore = async (retry: boolean) => {
    setBusy(true);
    setError(undefined);
    setMessage(undefined);
    try {
      const restored = await actions.restoreBackup(retry ? key : undefined, retry);
      setNeedsKey(false);
      setKey('');
      if (restored) {
        setMessage(t('device.restore.done', {name: restored.name}));
        setFeaturesOff(restored.featuresOff);
        setKeyUsed(retry);
        onRestored(restored);
      }
    } catch (reason) {
      const keyNeeded = reason instanceof DeviceSessionError && keyCodes.has(reason.code);
      // A key can be typed, or typed again; anything else ends the restore.
      setNeedsKey(keyNeeded);
      if (!keyNeeded) setKey('');
      setError(keyNeeded && !retry ? undefined : backupMessage(reason));
      // The device had the workspace and listed it again.
      if (reason instanceof DeviceSessionError && reason.code === 'local.workspace_found') onFound?.();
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
    if (!key.trim()) { setError(t('device.restore.key_missing')); return; }
    void restore(true);
  };

  return <div className="device-gate__restore">
    {message && <div role="status" ref={outcome} tabIndex={-1}><p>{message}</p><p>{t('device.restore.own_choices')}</p>{featuresOff.length > 0 && <p>{t('device.restore.features_off', {count: featuresOff.length, features: t.intl.formatList(featuresOff, {type: 'conjunction'})})}</p>}</div>}
    {!needsKey && <>
      {error && <p className="device-gate__error" role="alert">{error}</p>}
      <Button variant="secondary" loading={busy} disabled={disabled} onClick={() => void restore(false)}>{t('device.restore.start')}</Button>
    </>}
    {needsKey && <form className="device-gate__form" onSubmit={submit} noValidate aria-label={t('device.restore.form')}>
      <label htmlFor="device-recovery-key">{t('device.backup.key.label')}</label>
      <input id="device-recovery-key" name="recovery-key" autoComplete="off" autoCapitalize="characters" spellCheck={false}
        value={key} aria-invalid={error ? true : undefined} aria-describedby={error ? 'device-recovery-key-error device-recovery-key-hint' : 'device-recovery-key-hint'}
        onChange={event => setKey(event.target.value)} />
      <p id="device-recovery-key-hint" className="device-gate__hint">{t('device.restore.key_hint')}</p>
      {error && <p id="device-recovery-key-error" className="device-gate__error" role="alert">{error}</p>}
      <Button type="submit" loading={busy}>{t('device.restore.submit')}</Button>
      <Button variant="quiet" disabled={busy} onClick={cancel}>{t('common.cancel')}</Button>
    </form>}
  </div>;
}
