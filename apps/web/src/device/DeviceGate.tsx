import React, {useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode} from 'react';
import {X} from '@phosphor-icons/react';
import {Alert, Button, IconButton} from '../components/ui';
import brandMark from '../assets/limiara-mark.svg';
import {createDeviceSessionClient, DeviceSessionError, pluginDescription, type DeviceSessionClient, type DeviceStatus, type LocalPlugin, type LocalPluginList, type LocalWorkspaceList} from './session';
import {autoBackupProblem, autoBackupSummary, backupIsDue, lastBackupEarlierKey, lastBackupOf, LocalBackups, RestoreBackup, type BackupActions} from './LocalBackups';
import {BatteryReports} from './BatteryReports';
import {BatteryGauge} from './BatteryGauge';
import {DeviceMenuProvider, type DeviceMenu} from './DeviceMenu';
import {createEnergyClient, type EnergyClient} from './energy';
import {formatLocale, quote, useLanguage, useT} from '../i18n';
import type {MessageId} from '../i18n/messages';
import './device.css';

/** How long after returning to the foreground the local list is read again. */
export const LOCALS_RECHECK_MS = 2_000;

/** Sent on the window when the open workspace's features change, so the shell reads its navigation again. */
export const FEATURES_CHANGED_EVENT = 'limiara:features-changed';

/** How often a local workspace's bar reads its automatic backups again. */
export const LOCAL_REFRESH_MS = 60_000;

/** How soon before the offline limit the app starts warning. */
const LEASE_WARNING_MS = 2 * 24 * 3600 * 1000;

function when(value: string): string {
  return new Date(value).toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'});
}

export type DeviceViewProps = {
  status: DeviceStatus;
  /** The address typed so far. */
  address: string;
  /** Why the last sign-in request was refused. */
  error?: string;
  busy?: boolean;
  confirmingSignOut?: boolean;
  /** When the lease warning is measured from; the current time in the app. */
  now?: number;
  onAddressChange: (address: string) => void;
  onSignIn: () => void;
  onDemo: () => void;
  onCancel: () => void;
  onAskSignOut: () => void;
  onKeep: () => void;
  onSignOut: () => void;
  /** The device's local workspaces; absent until read. */
  locals?: LocalWorkspaceList;
  localName?: string;
  localOwner?: string;
  /** Why the last local workspace request was refused. */
  localError?: string;
  creatingLocal?: boolean;
  /** The local workspace whose delete is being confirmed. */
  confirmingDelete?: string;
  /** Show the reminder that a local workspace has no backup, or none for a week. */
  backupReminder?: boolean;
  onDismissReminder?: () => void;
  onLocalNameChange?: (name: string) => void;
  onLocalOwnerChange?: (name: string) => void;
  onStartCreating?: () => void;
  onStopCreating?: () => void;
  onCreateLocal?: () => void;
  onOpenLocal?: (id: string) => void;
  onAskDelete?: (id: string) => void;
  onDeleteLocal?: (id: string) => void;
  /** The plugins the app carries, and which are on in the open local workspace. */
  plugins?: LocalPluginList;
  /** The plugins a new local workspace starts with. */
  chosenPlugins?: string[];
  onChoosePlugin?: (id: string, chosen: boolean) => void;
  /** The open local workspace's features are shown. */
  showingFeatures?: boolean;
  /** Why the last change to the features was refused. */
  featuresError?: string;
  onShowFeatures?: (showing: boolean) => void;
  onSetPlugin?: (id: string, enabled: boolean) => void;
  /** Backups and restore, where the device can show its export sheet and file picker. */
  backupActions?: BackupActions;
  /** The open local workspace's backups are shown. */
  showingBackups?: boolean;
  onShowBackups?: (showing: boolean) => void;
  /** A recovery key is on screen: the bar waits until the member has kept it. */
  showingKey?: boolean;
  onKeyShown?: (shown: boolean) => void;
  /** A backup was restored: the list is read again. */
  onRestored?: () => void;
  /** Read the device's state again, as after automatic backups were turned on or off. */
  onRefresh?: () => void;
  /** The battery reports the device keeps; absent outside the device shell. */
  energy?: EnergyClient;
  children?: ReactNode;
};

/**
 * The device's sign-in states; once a workspace is open, the statuses that
 * need attention above it, and the workspace's controls for the app's menu.
 */
export function DeviceSessionView(props: DeviceViewProps) {
  const t = useT();
  const {status} = props;
  if (status.phase === 'ready' || status.phase === 'demo' || status.phase === 'local') {
    const notices = deviceNotices(props, t);
    const {energy} = props;
    const canShare = status.phase === 'ready';
    const menu: DeviceMenu = {
      section: status.phase === 'local' ? <LocalSection {...props} /> : <SyncedSection {...props} />,
      exit: <DeviceExit {...props} />,
      attention: notices.length > 0,
      holdOpen: Boolean(props.showingKey),
      battery: energy ? titleId => <BatteryReports client={energy} canShare={canShare} titleId={titleId} /> : undefined,
    };
    return <div className="device-app">
      <DeviceNotices notices={notices} />
      <DeviceMenuProvider value={menu}><div className="device-app__workspace">{props.children}</div></DeviceMenuProvider>
    </div>;
  }
  return <main className="device-gate">
    <section className="device-gate__panel" aria-labelledby="device-gate-title">
      <img className="device-gate__mark" src={brandMark} alt="" />
      {status.phase === 'signed_out' && <SignInForm {...props} />}
      {status.phase === 'signed_out' && <LocalWorkspaces {...props} />}
      {status.phase === 'signed_out' && props.energy && <div className="device-gate__battery"><BatteryGauge client={props.energy} /></div>}
      {status.phase === 'browser' && <>
        <h1 id="device-gate-title">{t('device.browser.title')}</h1>
        <p>{status.server ? t.rich('device.browser.opened_for', {server: quote(status.server)}) : t('device.browser.opened')}</p>
        <progress aria-label={t('device.browser.waiting')} />
        <Button variant="secondary" onClick={props.onCancel}>{t('common.cancel')}</Button>
      </>}
      {status.phase === 'signing_out' && <>
        <h1 id="device-gate-title">{t('device.signing_out.title')}</h1>
        <p>{status.workspace ? t.rich('device.signing_out.deleting_named', {workspace: quote(status.workspace)}) : t('device.signing_out.deleting')}</p>
        <progress aria-label={t('device.signing_out.progress')} />
      </>}
      {status.phase === 'syncing' && <>
        <h1 id="device-gate-title">{status.workspace ? t.rich('device.syncing.title_named', {workspace: quote(status.workspace)}) : t('device.syncing.title')}</h1>
        <p>{status.member ? t.rich('device.syncing.signed_in_as', {member: quote(status.member)}) : t('device.syncing.signed_in')}</p>
        {status.syncHeld
          ? <Alert variant="info" title={status.syncHeldFor === 'power' ? t('device.sync_held.power_title') : t('device.sync_held.wifi_title')}>
              {status.syncHeldFor === 'power' ? t('device.syncing.held_power') : t('device.syncing.held_wifi')}
            </Alert>
          : <progress aria-label={t('device.syncing.progress')} />}
        {/* The device's sync error is its own English text, with no code yet: the member gets the catalogue's words, never that text (ADR 0042 §5). */}
        {status.syncError && <Alert variant="warning" title={t('device.syncing.unreachable_title')}>{t('device.syncing.unreachable')}</Alert>}
      </>}
    </section>
  </main>;
}

function SignInForm({status, address, error, busy, onAddressChange, onSignIn, onDemo}: DeviceViewProps) {
  const t = useT();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    onSignIn();
  };
  return <>
    <h1 id="device-gate-title">{t('device.sign_in.title')}</h1>
    {status.notice && <Alert variant="info" title={status.notice} />}
    <form className="device-gate__form" onSubmit={submit} noValidate>
      <label htmlFor="device-address">{t('device.sign_in.address')}</label>
      <input id="device-address" name="address" type="url" inputMode="url" autoComplete="url" required
        placeholder={t('device.sign_in.address_placeholder')} value={address}
        aria-invalid={error ? true : undefined} aria-describedby={error ? 'device-address-hint device-address-error' : 'device-address-hint'}
        onChange={event => onAddressChange(event.target.value)} />
      <p id="device-address-hint" className="device-gate__hint">{t('device.sign_in.address_hint')}</p>
      {error && <p id="device-address-error" className="device-gate__error" role="alert">{error}</p>}
      <Button type="submit" loading={busy}>{t('device.sign_in.continue')}</Button>
    </form>
    <Button variant="quiet" onClick={onDemo} disabled={busy}>{t('device.sign_in.demo')}</Button>
  </>;
}

/** The sign-in screen's local workspaces: open one, or create one. */
function LocalWorkspaces({status, locals, localName = '', localOwner = '', localError, busy, creatingLocal, confirmingDelete, plugins, chosenPlugins, onChoosePlugin, backupActions, onRestored,
  onLocalNameChange, onLocalOwnerChange, onStartCreating, onStopCreating, onCreateLocal, onOpenLocal, onAskDelete, onDeleteLocal, onKeep}: DeviceViewProps) {
  const t = useT();
  if (!locals) return null;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    onCreateLocal?.();
  };
  const unavailable = locals.unavailable !== null;
  return <section className="device-gate__local" aria-labelledby="device-local-title">
    <h2 id="device-local-title">{t('device.local.title')}</h2>
    <p>{locals.canExport && backupActions ? t('device.local.intro_backups') : t('device.local.intro_no_backups')}</p>
    {unavailable && <Alert variant="warning" title={t('device.local.unavailable')}>{locals.unavailable}</Alert>}
    {localError && !creatingLocal && <p className="device-gate__error" role="alert">{localError}</p>}
    {locals.workspaces.length > 0 && <ul className="device-gate__locals">
      {locals.workspaces.map(local => <li key={local.id}>
        <span><strong>{local.name}</strong><br /><span className="device-gate__hint">{local.openedAt ? t.rich('device.local.owner_opened', {owner: quote(local.ownerName), opened: when(local.openedAt)}) : local.ownerName}</span></span>
        {confirmingDelete === local.id
          ? <DeleteConfirmation name={local.name} lastBackupAt={lastBackupOf(local.id, status, locals)} earlierKey={lastBackupEarlierKey(local.id, status, locals)} busy={busy} onDelete={() => onDeleteLocal?.(local.id)} onKeep={onKeep} />
          : <span className="device-gate__actions">
              <Button size="small" variant="secondary" disabled={busy || unavailable} aria-label={t.accessibleName('device.local.open_named', {name: local.name})} onClick={() => onOpenLocal?.(local.id)}>{t('common.open')}</Button>
              {locals.canDelete && <Button size="small" variant="quiet" disabled={busy || unavailable} aria-label={t.accessibleName('device.local.delete_named', {name: local.name})} onClick={() => onAskDelete?.(local.id)}>{t('device.local.delete_ellipsis')}</Button>}
            </span>}
      </li>)}
    </ul>}
    {!unavailable && !creatingLocal && <Button variant="secondary" onClick={onStartCreating} disabled={busy}>{t('device.local.create')}</Button>}
    {!unavailable && !creatingLocal && locals.canExport && backupActions && <RestoreBackup actions={backupActions} disabled={busy} onRestored={() => onRestored?.()} onFound={() => onRestored?.()} />}
    {!unavailable && creatingLocal && <form className="device-gate__form" onSubmit={submit} noValidate aria-label={t('device.local.create')}>
      <label htmlFor="device-local-name">{t('device.local.name')}</label>
      <input id="device-local-name" name="name" maxLength={80} required autoComplete="off" value={localName}
        aria-invalid={localError ? true : undefined} aria-describedby={localError ? 'device-local-error' : undefined}
        onChange={event => onLocalNameChange?.(event.target.value)} />
      <label htmlFor="device-local-owner">{t('device.local.owner')}</label>
      <input id="device-local-owner" name="owner" maxLength={80} required autoComplete="name" value={localOwner}
        aria-describedby="device-local-owner-hint" onChange={event => onLocalOwnerChange?.(event.target.value)} />
      <p id="device-local-owner-hint" className="device-gate__hint">{t('device.local.owner_hint')}</p>
      {plugins && plugins.plugins.length > 0 && <fieldset className="device-gate__plugins">
        <legend>{t('device.local.start_with')}</legend>
        {plugins.plugins.map(plugin => <PluginChoice key={plugin.id} plugin={plugin} name="device-local-plugin" disabled={busy}
          checked={chosenPlugins?.includes(plugin.id) ?? true} onChange={chosen => onChoosePlugin?.(plugin.id, chosen)} />)}
        <p className="device-gate__hint">{t('device.local.start_with_hint')}</p>
      </fieldset>}
      {localError && <p id="device-local-error" className="device-gate__error" role="alert">{localError}</p>}
      <Button type="submit" loading={busy}>{t('device.local.create_and_open')}</Button>
      <Button variant="quiet" onClick={onStopCreating} disabled={busy}>{t('common.cancel')}</Button>
    </form>}
  </section>;
}

/** One plugin as a labelled checkbox, with what it adds. */
function PluginChoice({plugin, name, checked, disabled, onChange}: {plugin: LocalPlugin; name: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void}) {
  const {language} = useLanguage();
  const description = pluginDescription(plugin, language);
  const id = `${name}-${plugin.id.replace(/[^a-zA-Z0-9_-]/g, '-')}`;
  return <div className="device-gate__plugin">
    <input id={id} type="checkbox" name={name} value={plugin.id} checked={checked} disabled={disabled}
      aria-describedby={description ? `${id}-description` : undefined} onChange={event => onChange(event.target.checked)} />
    <label htmlFor={id}>{plugin.name}</label>
    {description && <p id={`${id}-description`} className="device-gate__hint">{description}</p>}
  </div>;
}

/** The open local workspace's features: the plugins the app carries, each on or off. */
function LocalFeatures({plugins, busy, featuresError, onShowFeatures, onSetPlugin}: DeviceViewProps) {
  const t = useT();
  return <section className="device-bar__features" aria-labelledby="device-features-title">
    <h2 id="device-features-title">{t('device.features.title')}</h2>
    {!plugins
      ? <progress aria-label={t('device.features.reading')} />
      : <>
          <p className="device-gate__hint">{t('device.features.hint')}</p>
          {plugins.plugins.map(plugin => <PluginChoice key={plugin.id} plugin={plugin} name="device-feature" disabled={busy || !plugins.open}
            checked={plugin.enabled} onChange={enabled => onSetPlugin?.(plugin.id, enabled)} />)}
        </>}
    {featuresError && <p className="device-gate__error" role="alert">{featuresError}</p>}
    <Button size="small" variant="secondary" onClick={() => onShowFeatures?.(false)}>{t('common.done')}</Button>
  </section>;
}

/** Asks before a delete, which the device then confirms with its owner check. Deleting leaves the backups where they are, but forgets their key. */
function DeleteConfirmation({name, lastBackupAt, earlierKey, busy, onDelete, onKeep}: {name: string | null; lastBackupAt: string | null | undefined; earlierKey: boolean; busy?: boolean; onDelete: () => void; onKeep: () => void}) {
  const t = useT();
  // A workspace without a name has its own sentence: a critical message never takes a translated fragment (ADR 0042 §8).
  return <div className="device-bar__confirm" role="group" aria-label={name === null ? t('device.delete.confirm_label_unnamed') : t.accessibleName('device.delete.confirm_label', {name})}>
    <span>{lastBackupAt
      ? name === null
        ? t(earlierKey ? 'device.delete.confirm_backup_earlier_key_unnamed' : 'device.delete.confirm_backup_unnamed', {when: when(lastBackupAt)})
        : t.rich(earlierKey ? 'device.delete.confirm_backup_earlier_key' : 'device.delete.confirm_backup', {name: quote(name), when: when(lastBackupAt)})
      : name === null ? t('device.delete.confirm_unnamed') : t.rich('device.delete.confirm', {name: quote(name)})}</span>
    <Button size="small" variant="danger" loading={busy} onClick={onDelete}>{t('common.delete')}</Button>
    <Button size="small" variant="secondary" onClick={onKeep}>{t('common.keep')}</Button>
  </div>;
}

/** A status about the open workspace that needs the member's attention. */
export type DeviceNotice = {
  /** Names the status: a hidden notice shows again once its status changes. */
  key: string;
  variant: 'danger' | 'warning';
  title?: string;
  body: ReactNode;
  /** A notice that blocks work, as a locked lease, cannot be hidden. */
  dismissible: boolean;
  /** Also run when the member hides it, as the backup reminder's OK. */
  onDismiss?: () => void;
};

/** Whether the offline lease is locked, and when it runs out if it is time to warn. */
function leaseState({status, now = Date.now()}: DeviceViewProps): {locked: boolean; warnAt: number | null} {
  const lease = status.lease;
  const expires = lease?.expiresAt ? new Date(lease.expiresAt).getTime() : null;
  return {locked: Boolean(lease?.locked), warnAt: !lease?.locked && expires !== null && expires - now < LEASE_WARNING_MS ? expires : null};
}

/** What the reminder says: that the app knows of no backup, that the last one needs an earlier recovery key, or when it was made. */
function backupReminderWords({status, locals, backupActions}: DeviceViewProps, t: ReturnType<typeof useT>): {title: string; body: string} {
  const last = lastBackupOf(status.localId, status, locals);
  if (last && lastBackupEarlierKey(status.localId, status, locals)) return {title: t('device.reminder.title_earlier_key'), body: t('device.reminder.body_earlier_key', {when: when(last)})};
  if (last) return {title: t('device.reminder.title_last', {when: when(last)}), body: t('device.reminder.body_last')};
  return {title: t('device.reminder.title'), body: locals?.canExport && backupActions ? t('device.reminder.body_backups') : t('device.reminder.body')};
}

/** The statuses of the open workspace that need attention: above it, and in the menu. */
function deviceNotices(props: DeviceViewProps, t: ReturnType<typeof useT>): DeviceNotice[] {
  const {status, backupReminder, localError, onDismissReminder} = props;
  const notices: DeviceNotice[] = [];
  if (status.phase === 'local') {
    const problem = autoBackupProblem(status.autoBackup);
    if (problem) notices.push({key: `backup-problem:${problem}`, variant: 'danger', body: problem, dismissible: true});
    if (backupReminder) {
      const {title, body} = backupReminderWords(props, t);
      // Hidden for its age, it still shows once a new recovery key makes it due again.
      const about = lastBackupEarlierKey(status.localId, status, props.locals) ? ':earlier-key' : '';
      notices.push({key: `backup-reminder${about}`, variant: 'warning', title, body, dismissible: true, onDismiss: onDismissReminder});
    }
    if (localError) notices.push({key: `local-error:${localError}`, variant: 'danger', body: localError, dismissible: true});
    return notices;
  }
  const {locked, warnAt} = leaseState(props);
  if (locked) notices.push({key: 'lease-locked', variant: 'danger', title: t('device.lease.locked_title'), body: t('device.lease.locked'), dismissible: false});
  if (warnAt !== null) notices.push({key: `lease-warning:${warnAt}`, variant: 'warning', title: t('device.lease.warning_title', {when: when(new Date(warnAt).toISOString())}), body: t('device.lease.warning'), dismissible: true});
  return notices;
}

/**
 * The statuses above the open workspace, each a slim notice the member can
 * hide until its status changes (kept in memory only). A locked lease
 * cannot be hidden. With nothing that needs attention, nothing is shown.
 */
function DeviceNotices({notices}: {notices: DeviceNotice[]}) {
  const t = useT();
  const [hidden, setHidden] = useState<string[]>([]);
  const keys = notices.map(notice => notice.key).join('\n');
  // A status that went away is forgotten, so it shows again if it comes back.
  useEffect(() => {
    const current = keys.split('\n');
    setHidden(previous => previous.every(key => current.includes(key)) ? previous : previous.filter(key => current.includes(key)));
  }, [keys]);
  const shown = notices.filter(notice => !notice.dismissible || !hidden.includes(notice.key));
  if (shown.length === 0) return null;
  return <div className="device-notices">
    {shown.map(notice => <div key={notice.key} className={`device-notice device-notice--${notice.variant}`} role={notice.variant === 'danger' ? 'alert' : 'status'}>
      {/* Slim: a titled status shows its title, and the menu's Workspace section has the rest; one that cannot be hidden shows all of it. */}
      <p className="device-notice__text">{notice.title ? <><strong>{notice.title}</strong>{notice.dismissible ? null : <>{' '}{notice.body}</>}</> : notice.body}</p>
      {notice.dismissible && <IconButton className="device-notice__hide" variant="quiet" label={t('device.notice.dismiss')} icon={<X aria-hidden="true" />}
        onClick={() => { notice.onDismiss?.(); setHidden(previous => [...previous, notice.key]); }} />}
    </div>)}
  </div>;
}

/** The menu's way out of the workspace, at its very bottom: close it, sign out, or leave the demonstration. */
function DeviceExit({status, busy, showingKey, confirmingDelete, confirmingSignOut, onAskSignOut, onKeep, onSignOut}: DeviceViewProps) {
  const t = useT();
  // While a recovery key is shown, or a delete is being confirmed, the workspace stays open.
  const waiting = busy || Boolean(showingKey) || Boolean(status.localId && confirmingDelete === status.localId);
  if (status.phase === 'local') return <Button variant="secondary" onClick={onSignOut} disabled={waiting}>{t('device.menu.close_workspace')}</Button>;
  if (status.phase === 'demo') return <Button variant="secondary" onClick={onSignOut} disabled={busy}>{t('device.bar.leave_demo')}</Button>;
  return confirmingSignOut
    ? <div className="device-bar__confirm" role="group" aria-label={t('device.sign_out.confirm_label')}>
        <span>{t('device.sign_out.confirm')}</span>
        <Button size="small" variant="danger" loading={busy} onClick={onSignOut}>{t('shell.user_menu.sign_out')}</Button>
        <Button size="small" variant="secondary" onClick={onKeep}>{t('common.keep')}</Button>
      </div>
    : <Button variant="secondary" onClick={onAskSignOut} disabled={busy}>{t('device.bar.sign_out')}</Button>;
}

/** The menu's section for an open local workspace: its state, features, backups, and delete after the device's owner check. */
function LocalSection(props: DeviceViewProps) {
  const {status, busy, locals, localError, confirmingDelete, backupReminder, showingFeatures, showingBackups, showingKey, backupActions, onKeep, onAskDelete, onDeleteLocal, onDismissReminder, onShowFeatures, onShowBackups, onKeyShown, onRefresh} = props;
  const canBackUp = Boolean(locals?.canExport && backupActions);
  const id = status.localId;
  const confirming = Boolean(id && confirmingDelete === id);
  // While a recovery key is shown, nothing may close the panel that holds it.
  const waiting = busy || Boolean(showingKey) || confirming;
  const t = useT();
  const problem = autoBackupProblem(status.autoBackup);
  const summary = autoBackupSummary(status.autoBackup);
  const reminder = backupReminderWords(props, t);
  return <>
    <p className="device-menu__summary"><strong>{status.workspace ?? t('shell.breadcrumb.workspace')}</strong>{' · '}{t('device.bar.local')}{summary ? <>{' · '}{summary}</> : null}</p>
    {problem && !showingBackups && <p className="device-gate__error">{problem}</p>}
    {backupReminder && <Alert variant="warning" role="note" title={reminder.title}>
      {reminder.body}
      {' '}<Button size="small" variant="secondary" onClick={onDismissReminder}>{t('common.ok')}</Button>
    </Alert>}
    {localError && <p className="device-gate__error">{localError}</p>}
    <div className="device-menu__actions">
      <Button variant="secondary" aria-expanded={showingFeatures ?? false} onClick={() => onShowFeatures?.(!showingFeatures)} disabled={waiting}>{t('device.features.title')}</Button>
      {showingFeatures && <LocalFeatures {...props} />}
      {canBackUp && <Button variant="secondary" aria-expanded={showingBackups ?? false} onClick={() => onShowBackups?.(!showingBackups)} disabled={waiting}>{t('device.bar.backups')}</Button>}
      {showingBackups && canBackUp && backupActions && <LocalBackups actions={backupActions} canAsk={locals?.canDelete ?? false} autoBackup={status.autoBackup}
        onAutoBackupChanged={onRefresh} keySharing={status.keySharing} onBackedUp={onRefresh} onKeySharingChanged={onRefresh} onDone={() => onShowBackups?.(false)} onKeyShown={onKeyShown} />}
      {id && confirming
        ? <DeleteConfirmation name={status.workspace} lastBackupAt={lastBackupOf(id, status, locals)} earlierKey={lastBackupEarlierKey(id, status, locals)} busy={busy} onDelete={() => onDeleteLocal?.(id)} onKeep={onKeep} />
        : id && locals?.canDelete
        ? <Button variant="danger" onClick={() => onAskDelete?.(id)} disabled={waiting}>{t('device.bar.delete_workspace')}</Button>
        : <span className="device-bar__note">{t('device.bar.owner_check_needed')}</span>}
    </div>
  </>;
}

/** The menu's section for a synced workspace, or the demonstration: its sync state and offline lease. */
function SyncedSection(props: DeviceViewProps) {
  const {status} = props;
  const t = useT();
  const {locked, warnAt} = leaseState(props);
  const demo = status.phase === 'demo';
  return <>
    <p className="device-menu__summary">
      <strong>{status.workspace ?? t('shell.breadcrumb.workspace')}</strong>
      {' · '}
      {demo ? t('device.bar.demo') : status.syncHeld
        ? status.syncHeldFor === 'power'
          ? t('device.bar.held_power')
          : t('device.bar.held_wifi')
        : status.syncError
        ? t('device.bar.offline')
        : status.lastSyncedAt ? t('device.bar.synced', {when: when(status.lastSyncedAt)}) : t('device.bar.syncing')}
    </p>
    {locked && <Alert variant="danger" role="note" title={t('device.lease.locked_title')}>{t('device.lease.locked')}</Alert>}
    {warnAt !== null && <Alert variant="warning" role="note" title={t('device.lease.warning_title', {when: when(new Date(warnAt).toISOString())})}>{t('device.lease.warning')}</Alert>}
  </>;
}

/** What a local workspace request asked the device's owner check for: deleting the workspace, or anything else. */
export type LocalAction = 'delete' | 'other';

/**
 * What the member is told when a local workspace request is refused. An
 * owner check that did not pass is said by what was asked: deleting kept
 * the workspace, anything else did nothing. Backups have their own words
 * (`backupMessage` in LocalBackups.tsx).
 */
export function localMessage(error: DeviceSessionError, t: (id: MessageId) => string, action: LocalAction): string {
  switch (error.code) {
    case 'device.owner_check_declined': return action === 'delete' ? t('errors.device.owner_check_declined') : t('errors.device.owner_check_declined_other');
    case 'device.owner_check_unavailable': return action === 'delete' ? t('errors.device.owner_check_unavailable') : t('errors.device.owner_check_unavailable_other');
    case 'local.files_missing': return t('errors.local.files_missing');
    case 'local.busy': return t('errors.local.busy');
    case 'device.local_unavailable': return t('device.local.unavailable');
    case 'local.plugin_unknown': return t('errors.local.plugin_unknown');
    case 'local.plugin_refused': return t('errors.local.plugin_refused');
    case 'local.not_open': return t('errors.local.not_open');
    // Other codes keep the device's own text until messages come from every code (ADR 0042 §5, slice 4).
    default: return error.message.charAt(0).toUpperCase() + error.message.slice(1) + (error.message.endsWith('.') ? '' : '.');
  }
}


const loadingStatus: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};

/**
 * Shows the app's sign-in until a workspace is open on the device, then the
 * web shell, whose menu holds the workspace's controls (DeviceMenu.tsx).
 */
export function DeviceGate({children, client: given, energy: givenEnergy}: {children: ReactNode; client?: DeviceSessionClient; energy?: EnergyClient}) {
  const t = useT();
  const client = useRef(given ?? createDeviceSessionClient()).current;
  const energy = useRef(givenEnergy ?? createEnergyClient()).current;
  const [status, setStatus] = useState<DeviceStatus>();
  const [address, setAddress] = useState('');
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const [locals, setLocals] = useState<LocalWorkspaceList>();
  const [localName, setLocalName] = useState('');
  const [localOwner, setLocalOwner] = useState('');
  const [localError, setLocalError] = useState<string>();
  const [creatingLocal, setCreatingLocal] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState<string>();
  const [plugins, setPlugins] = useState<LocalPluginList>();
  // Unticked plugins: a new workspace starts with every other one.
  const [unchosen, setUnchosen] = useState<string[]>([]);
  const [showingFeatures, setShowingFeatures] = useState(false);
  const [featuresError, setFeaturesError] = useState<string>();
  const [showingBackups, setShowingBackups] = useState(false);
  const [showingKey, setShowingKey] = useState(false);
  // The local workspace whose no-backup reminder was dismissed: each
  // opening shows it again.
  const [reminded, setReminded] = useState<string | null>(null);
  const suggested = useRef(false);

  const refresh = useCallback(async (signal?: AbortSignal) => {
    try {
      const next = await client.status(signal);
      setStatus(next);
      setUnavailable(false);
    } catch {
      if (!signal?.aborted) setUnavailable(true);
    }
  }, [client]);

  useEffect(() => {
    const controller = new AbortController();
    void refresh(controller.signal);
    return () => controller.abort();
  }, [refresh]);

  // The address from the device's settings, offered once.
  useEffect(() => {
    if (suggested.current || !status) return;
    suggested.current = true;
    if (status.suggestedAddress) setAddress(current => current || status.suggestedAddress || '');
    if (status.defaultOwnerName) setLocalOwner(current => current || status.defaultOwnerName || '');
  }, [status]);

  // The local workspaces, read on the sign-in screen and under a local workspace.
  const phase = status?.phase;
  // Closing the workspace forgets the dismissal, so the next opening reminds again.
  useEffect(() => {
    if (phase !== 'local') setReminded(null);
    setShowingFeatures(false);
    setFeaturesError(undefined);
    setShowingBackups(false);
    setShowingKey(false);
  }, [phase]);
  // What a new workspace can start with, or what is on in the open one.
  useEffect(() => {
    if (!creatingLocal && !showingFeatures) return;
    const controller = new AbortController();
    setPlugins(undefined);
    client.localPlugins(controller.signal).then(setPlugins).catch(() => {
      if (!controller.signal.aborted && showingFeatures) setFeaturesError(t('device.features.read_failed'));
    });
    return () => controller.abort();
  }, [client, creatingLocal, showingFeatures, t]);
  const readLocals = useCallback(async (signal?: AbortSignal) => {
    try {
      setLocals(await client.localWorkspaces(signal));
    } catch {
      if (!signal?.aborted) setLocals(undefined);
    }
  }, [client]);
  useEffect(() => {
    if (phase !== 'signed_out' && phase !== 'local') return;
    const controller = new AbortController();
    void readLocals(controller.signal);
    // Back in the foreground, as after unlocking the phone or setting a
    // passcode in Settings: what the device allows may have changed. The
    // shell rechecks protection as the phone unlocks, so the list is read
    // again a moment later too.
    let later: number | undefined;
    const onVisible = () => {
      if (document.visibilityState !== 'visible') return;
      void readLocals(controller.signal);
      window.clearTimeout(later);
      later = window.setTimeout(() => void readLocals(controller.signal), LOCALS_RECHECK_MS);
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      window.clearTimeout(later);
      controller.abort();
    };
  }, [phase, readLocals]);

  // A local workspace's bar shows its automatic backups, which the device
  // makes on its own: read again when the app comes back to the foreground,
  // and now and then while it stays open.
  useEffect(() => {
    if (phase !== 'local') return;
    const onVisible = () => {
      if (document.visibilityState === 'visible') void refresh();
    };
    document.addEventListener('visibilitychange', onVisible);
    const interval = window.setInterval(() => void refresh(), LOCAL_REFRESH_MS);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      window.clearInterval(interval);
    };
  }, [phase, refresh]);

  // Quick while the browser or the first sync is under way, slow once open.
  useEffect(() => {
    if (!phase || phase === 'signed_out' || phase === 'demo' || phase === 'local') return;
    const interval = window.setInterval(() => void refresh(), phase === 'ready' ? 30_000 : 1_000);
    return () => window.clearInterval(interval);
  }, [phase, refresh]);

  const run = async (action: () => Promise<DeviceStatus>) => {
    setBusy(true);
    setError(undefined);
    try {
      setStatus(await action());
    } catch (reason) {
      setError(reason instanceof DeviceSessionError ? reason.message : t('device.error.generic'));
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  const runLocal = async (asked: LocalAction, action: () => Promise<DeviceStatus>, after?: () => void) => {
    setBusy(true);
    setLocalError(undefined);
    try {
      setStatus(await action());
      after?.();
    } catch (reason) {
      setLocalError(reason instanceof DeviceSessionError ? localMessage(reason, t, asked) : t('device.error.generic'));
    } finally {
      setBusy(false);
      setConfirmingDelete(undefined);
      void readLocals();
    }
  };

  const setPlugin = async (id: string, enabled: boolean) => {
    setBusy(true);
    setFeaturesError(undefined);
    try {
      setPlugins(await client.setLocalPlugins({[id]: enabled}));
      window.dispatchEvent(new Event(FEATURES_CHANGED_EVENT));
    } catch (reason) {
      setFeaturesError(reason instanceof DeviceSessionError ? localMessage(reason, t, 'other') : t('device.error.generic'));
    } finally {
      setBusy(false);
    }
  };

  if (unavailable) return <main className="device-gate"><section className="device-gate__panel"><Alert variant="danger" title={t('device.start_failed.title')}>{t('device.start_failed')}</Alert></section></main>;
  if (!status) return <main className="device-gate" aria-busy="true"><section className="device-gate__panel"><progress aria-label={t('device.opening')} /></section></main>;
  // Which reminder about backups the member hid: a new recovery key makes another.
  const earlierKey = lastBackupEarlierKey(status.localId, status, locals);
  const reminder = `${status.localId ?? ''}${earlierKey ? ':earlier-key' : ''}`;
  return <DeviceSessionView status={status ?? loadingStatus} address={address} error={error} busy={busy} confirmingSignOut={confirming}
    onAddressChange={setAddress}
    onSignIn={() => {
      if (!address.trim()) { setError(t('device.sign_in.address_missing')); return; }
      void run(() => client.signIn(address.trim()));
    }}
    onDemo={() => void run(() => client.openDemo())}
    onCancel={() => void run(() => client.signOut())}
    onAskSignOut={() => setConfirming(true)}
    onKeep={() => { setConfirming(false); setConfirmingDelete(undefined); }}
    onSignOut={() => void run(() => client.signOut())}
    locals={locals} localName={localName} localOwner={localOwner} localError={localError}
    creatingLocal={creatingLocal} confirmingDelete={confirmingDelete}
    backupReminder={status.phase === 'local' && status.remindNoBackup && !status.autoBackup?.on && backupIsDue(lastBackupOf(status.localId, status, locals), Date.now(), earlierKey) && reminded !== reminder}
    onDismissReminder={() => setReminded(reminder)}
    onLocalNameChange={setLocalName} onLocalOwnerChange={setLocalOwner}
    onStartCreating={() => { setLocalError(undefined); setCreatingLocal(true); }}
    onStopCreating={() => { setLocalError(undefined); setCreatingLocal(false); }}
    onCreateLocal={() => {
      if (!localName.trim()) { setLocalError(t('device.local.name_missing')); return; }
      if (!localOwner.trim()) { setLocalError(t('device.local.owner_missing')); return; }
      // Without the list, the app's own default: every plugin it carries.
      const chosen = plugins?.plugins.map(plugin => plugin.id).filter(id => !unchosen.includes(id));
      void runLocal('other', () => client.createLocal(localName.trim(), localOwner.trim(), chosen), () => {
        setCreatingLocal(false);
        setLocalName('');
        setUnchosen([]);
      });
    }}
    onOpenLocal={id => void runLocal('other', () => client.openLocal(id))}
    onAskDelete={id => { setLocalError(undefined); setConfirmingDelete(id); void readLocals(); }}
    onDeleteLocal={id => void runLocal('delete', () => client.deleteLocal(id))}
    plugins={plugins} showingFeatures={showingFeatures} featuresError={featuresError}
    chosenPlugins={plugins?.plugins.map(plugin => plugin.id).filter(id => !unchosen.includes(id))}
    onChoosePlugin={(id, chosen) => setUnchosen(current => chosen ? current.filter(item => item !== id) : [...current.filter(item => item !== id), id])}
    onShowFeatures={showing => { setFeaturesError(undefined); setShowingFeatures(showing); }}
    onSetPlugin={(id, enabled) => void setPlugin(id, enabled)}
    backupActions={client} showingBackups={showingBackups} onShowBackups={setShowingBackups}
    showingKey={showingKey} onKeyShown={setShowingKey}
    onRestored={() => void readLocals()}
    onRefresh={() => { void refresh(); void readLocals(); }}
    energy={energy}>
    {children}
  </DeviceSessionView>;
}
