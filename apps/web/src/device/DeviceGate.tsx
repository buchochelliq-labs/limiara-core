import React, {useCallback, useEffect, useRef, useState, type FormEvent, type ReactNode} from 'react';
import {Alert, Button} from '../components/ui';
import brandMark from '../assets/limiara-mark.svg';
import {createDeviceSessionClient, DeviceSessionError, type DeviceSessionClient, type DeviceStatus, type LocalPlugin, type LocalPluginList, type LocalWorkspaceList} from './session';
import {autoBackupProblem, autoBackupSummary, LocalBackups, RestoreBackup, type BackupActions} from './LocalBackups';
import {BatteryUse} from './BatteryReports';
import {createEnergyClient, type EnergyClient} from './energy';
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
  return new Date(value).toLocaleString(undefined, {dateStyle: 'medium', timeStyle: 'short'});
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
  /** Show the reminder that a local workspace has no backup. */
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

/** The device's sign-in states, and the bar above an open workspace. */
export function DeviceSessionView(props: DeviceViewProps) {
  const {status} = props;
  if (status.phase === 'ready' || status.phase === 'demo' || status.phase === 'local') {
    return <div className="device-app">
      <DeviceBar {...props} />
      <div className="device-app__workspace">{props.children}</div>
    </div>;
  }
  return <main className="device-gate">
    <section className="device-gate__panel" aria-labelledby="device-gate-title">
      <img className="device-gate__mark" src={brandMark} alt="" />
      {status.phase === 'signed_out' && <SignInForm {...props} />}
      {status.phase === 'signed_out' && <LocalWorkspaces {...props} />}
      {status.phase === 'signed_out' && props.energy && <div className="device-gate__battery"><BatteryUse client={props.energy} disabled={props.busy} /></div>}
      {status.phase === 'browser' && <>
        <h1 id="device-gate-title">Finish signing in in your browser</h1>
        <p>Your browser opened the sign-in page{status.server ? ` for ${status.server}` : ''}. Come back here when it says you can close it.</p>
        <progress aria-label="Waiting for the browser" />
        <Button variant="secondary" onClick={props.onCancel}>Cancel</Button>
      </>}
      {status.phase === 'signing_out' && <>
        <h1 id="device-gate-title">Signing out</h1>
        <p>Deleting this device's copy of {status.workspace ?? 'the workspace'}. You can sign in again in a moment.</p>
        <progress aria-label="Deleting this device's copy" />
      </>}
      {status.phase === 'syncing' && <>
        <h1 id="device-gate-title">Bringing {status.workspace ?? 'your workspace'} to this device</h1>
        <p>Signed in{status.member ? ` as ${status.member}` : ''}. The first sync copies the records you can see, so you can keep working offline.</p>
        {status.syncHeld
          ? <Alert variant="info" title={status.syncHeldFor === 'power' ? 'Waiting for power' : 'Waiting for Wi-Fi'}>
              {status.syncHeldFor === 'power'
                ? 'Syncing only while charging is on in this app’s settings. The first sync starts once the device is charging.'
                : 'Syncing on mobile data is off in this app’s settings. The first sync starts on another network.'}
            </Alert>
          : <progress aria-label="First sync in progress" />}
        {status.syncError && <Alert variant="warning" title="The server could not be reached">The app keeps trying. {status.syncError}</Alert>}
      </>}
    </section>
  </main>;
}

function SignInForm({status, address, error, busy, onAddressChange, onSignIn, onDemo}: DeviceViewProps) {
  const submit = (event: FormEvent) => {
    event.preventDefault();
    onSignIn();
  };
  return <>
    <h1 id="device-gate-title">Sign in to your workspace</h1>
    {status.notice && <Alert variant="info" title={status.notice} />}
    <form className="device-gate__form" onSubmit={submit} noValidate>
      <label htmlFor="device-address">Workspace address</label>
      <input id="device-address" name="address" type="url" inputMode="url" autoComplete="url" required
        placeholder="https://limiara.example.com/workspaces/…" value={address}
        aria-invalid={error ? true : undefined} aria-describedby={error ? 'device-address-hint device-address-error' : 'device-address-hint'}
        onChange={event => onAddressChange(event.target.value)} />
      <p id="device-address-hint" className="device-gate__hint">Find it on the web in Settings → Devices. You sign in in your browser, so this app never sees your password.</p>
      {error && <p id="device-address-error" className="device-gate__error" role="alert">{error}</p>}
      <Button type="submit" loading={busy}>Continue in your browser</Button>
    </form>
    <Button variant="quiet" onClick={onDemo} disabled={busy}>Explore a demonstration workspace</Button>
  </>;
}

function when_(value: string | null): string | null {
  return value ? when(value) : null;
}

/** The sign-in screen's local workspaces: open one, or create one. */
function LocalWorkspaces({locals, localName = '', localOwner = '', localError, busy, creatingLocal, confirmingDelete, plugins, chosenPlugins, onChoosePlugin, backupActions, onRestored,
  onLocalNameChange, onLocalOwnerChange, onStartCreating, onStopCreating, onCreateLocal, onOpenLocal, onAskDelete, onDeleteLocal, onKeep}: DeviceViewProps) {
  if (!locals) return null;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    onCreateLocal?.();
  };
  const unavailable = locals.unavailable !== null;
  return <section className="device-gate__local" aria-labelledby="device-local-title">
    <h2 id="device-local-title">Local workspaces</h2>
    <p>A local workspace lives only on this device, with no server and no account. {locals.canExport && backupActions
      ? 'Export a backup from the workspace’s Backups to keep a copy: if this device is lost, a workspace without one is lost with it.'
      : 'There is no backup on this device: if it is lost, so is the workspace.'}</p>
    {unavailable && <Alert variant="warning" title="Local workspaces are unavailable on this device">{locals.unavailable}</Alert>}
    {localError && !creatingLocal && <p className="device-gate__error" role="alert">{localError}</p>}
    {locals.workspaces.length > 0 && <ul className="device-gate__locals">
      {locals.workspaces.map(local => <li key={local.id}>
        <span><strong>{local.name}</strong><br /><span className="device-gate__hint">{local.ownerName}{when_(local.openedAt) ? ` · opened ${when_(local.openedAt)}` : ''}</span></span>
        {confirmingDelete === local.id
          ? <DeleteConfirmation name={local.name} busy={busy} onDelete={() => onDeleteLocal?.(local.id)} onKeep={onKeep} />
          : <span className="device-gate__actions">
              <Button size="small" variant="secondary" disabled={busy || unavailable} aria-label={`Open ${local.name}`} onClick={() => onOpenLocal?.(local.id)}>Open</Button>
              {locals.canDelete && <Button size="small" variant="quiet" disabled={busy || unavailable} aria-label={`Delete ${local.name}`} onClick={() => onAskDelete?.(local.id)}>Delete…</Button>}
            </span>}
      </li>)}
    </ul>}
    {!unavailable && !creatingLocal && <Button variant="secondary" onClick={onStartCreating} disabled={busy}>Create a local workspace</Button>}
    {!unavailable && !creatingLocal && locals.canExport && backupActions && <RestoreBackup actions={backupActions} disabled={busy} onRestored={() => onRestored?.()} />}
    {!unavailable && creatingLocal && <form className="device-gate__form" onSubmit={submit} noValidate aria-label="Create a local workspace">
      <label htmlFor="device-local-name">Workspace name</label>
      <input id="device-local-name" name="name" maxLength={80} required autoComplete="off" value={localName}
        aria-invalid={localError ? true : undefined} aria-describedby={localError ? 'device-local-error' : undefined}
        onChange={event => onLocalNameChange?.(event.target.value)} />
      <label htmlFor="device-local-owner">Your name</label>
      <input id="device-local-owner" name="owner" maxLength={80} required autoComplete="name" value={localOwner}
        aria-describedby="device-local-owner-hint" onChange={event => onLocalOwnerChange?.(event.target.value)} />
      <p id="device-local-owner-hint" className="device-gate__hint">Shown as the owner of what you create. It stays on this device.</p>
      {plugins && plugins.plugins.length > 0 && <fieldset className="device-gate__plugins">
        <legend>Start with</legend>
        {plugins.plugins.map(plugin => <PluginChoice key={plugin.id} plugin={plugin} name="device-local-plugin" disabled={busy}
          checked={chosenPlugins?.includes(plugin.id) ?? true} onChange={chosen => onChoosePlugin?.(plugin.id, chosen)} />)}
        <p className="device-gate__hint">You can turn these on or off later from the workspace’s Features.</p>
      </fieldset>}
      {localError && <p id="device-local-error" className="device-gate__error" role="alert">{localError}</p>}
      <Button type="submit" loading={busy}>Create and open</Button>
      <Button variant="quiet" onClick={onStopCreating} disabled={busy}>Cancel</Button>
    </form>}
  </section>;
}

/** One plugin as a labelled checkbox, with what it adds. */
function PluginChoice({plugin, name, checked, disabled, onChange}: {plugin: LocalPlugin; name: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void}) {
  const id = `${name}-${plugin.id.replace(/[^a-zA-Z0-9_-]/g, '-')}`;
  return <div className="device-gate__plugin">
    <input id={id} type="checkbox" name={name} value={plugin.id} checked={checked} disabled={disabled}
      aria-describedby={plugin.description ? `${id}-description` : undefined} onChange={event => onChange(event.target.checked)} />
    <label htmlFor={id}>{plugin.name}</label>
    {plugin.description && <p id={`${id}-description`} className="device-gate__hint">{plugin.description}</p>}
  </div>;
}

/** The open local workspace's features: the plugins the app carries, each on or off. */
function LocalFeatures({plugins, busy, featuresError, onShowFeatures, onSetPlugin}: DeviceViewProps) {
  return <section className="device-bar__features" aria-labelledby="device-features-title">
    <h2 id="device-features-title">Features</h2>
    {!plugins
      ? <progress aria-label="Reading the features" />
      : <>
          <p className="device-gate__hint">Turning a feature off hides its pages and keeps its records, ready for when it is turned on again.</p>
          {plugins.plugins.map(plugin => <PluginChoice key={plugin.id} plugin={plugin} name="device-feature" disabled={busy || !plugins.open}
            checked={plugin.enabled} onChange={enabled => onSetPlugin?.(plugin.id, enabled)} />)}
        </>}
    {featuresError && <p className="device-gate__error" role="alert">{featuresError}</p>}
    <Button size="small" variant="secondary" onClick={() => onShowFeatures?.(false)}>Done</Button>
  </section>;
}

function DeviceBar(props: DeviceViewProps) {
  if (props.status.phase === 'local') return <LocalBar {...props} />;
  return <SyncedBar {...props} />;
}

/** Asks before a delete, which the device then confirms with its owner check. */
function DeleteConfirmation({name, busy, onDelete, onKeep}: {name: string; busy?: boolean; onDelete: () => void; onKeep: () => void}) {
  return <div className="device-bar__confirm" role="group" aria-label={`Confirm deleting ${name}`}>
    <span>Delete “{name}” and everything in it from this device? This cannot be undone, and there is no backup. The device asks for Face ID, Touch ID or its passcode first.</span>
    <Button size="small" variant="danger" loading={busy} onClick={onDelete}>Delete</Button>
    <Button size="small" variant="secondary" onClick={onKeep}>Keep</Button>
  </div>;
}

/** The bar above a local workspace: close it, or delete it after the device's owner check. */
function LocalBar(props: DeviceViewProps) {
  const {status, busy, locals, localError, confirmingDelete, backupReminder, showingFeatures, showingBackups, showingKey, backupActions, onKeep, onSignOut, onAskDelete, onDeleteLocal, onDismissReminder, onShowFeatures, onShowBackups, onKeyShown, onRefresh} = props;
  const canBackUp = Boolean(locals?.canExport && backupActions);
  // While a recovery key is shown, nothing may close the panel that holds it.
  const waiting = busy || Boolean(showingKey);
  const id = status.localId;
  return <div className="device-bar" role="region" aria-label="This device">
    <p className="device-bar__summary"><strong>{status.workspace ?? 'Workspace'}</strong> · local workspace, only on this device{autoBackupSummary(status.autoBackup) ? ` · ${autoBackupSummary(status.autoBackup)}` : ''}</p>
    {autoBackupProblem(status.autoBackup) && !showingBackups && <p className="device-gate__error" role="alert">{autoBackupProblem(status.autoBackup)}</p>}
    {backupReminder && <Alert variant="warning" title="There is no backup of this workspace">
      It lives only on this device: if the device is lost, reset or replaced, the workspace is gone.{canBackUp ? ' Turn on automatic backups, or export a backup, from Backups to keep a copy.' : ''} You can turn this reminder off in the app’s settings.
      {' '}<Button size="small" variant="secondary" onClick={onDismissReminder}>OK</Button>
    </Alert>}
    {localError && <p className="device-gate__error" role="alert">{localError}</p>}
    {id && confirmingDelete === id
      ? <DeleteConfirmation name={status.workspace ?? 'this workspace'} busy={busy} onDelete={() => onDeleteLocal?.(id)} onKeep={onKeep} />
      : <>
          <Button size="small" variant="secondary" onClick={onSignOut} disabled={waiting}>Close</Button>
          <Button size="small" variant="secondary" aria-expanded={showingFeatures ?? false} onClick={() => onShowFeatures?.(!showingFeatures)} disabled={waiting}>Features</Button>
          {canBackUp && <Button size="small" variant="secondary" aria-expanded={showingBackups ?? false} onClick={() => onShowBackups?.(!showingBackups)} disabled={waiting}>Backups</Button>}
          <BatteryUse client={props.energy} disabled={waiting} />
          {id && locals?.canDelete
            ? <Button size="small" variant="danger" onClick={() => onAskDelete?.(id)} disabled={waiting}>Delete this workspace…</Button>
            : <span className="device-bar__note">Deleting needs this device's owner check: Face ID, Touch ID or a passcode.</span>}
        </>}
    {showingFeatures && <LocalFeatures {...props} />}
    {showingBackups && canBackUp && backupActions && <LocalBackups actions={backupActions} canAsk={locals?.canDelete ?? false} autoBackup={status.autoBackup}
      onAutoBackupChanged={onRefresh} keySharing={status.keySharing} onKeySharingChanged={onRefresh} onDone={() => onShowBackups?.(false)} onKeyShown={onKeyShown} />}
  </div>;
}

function SyncedBar({status, busy, confirmingSignOut, now = Date.now(), energy, onAskSignOut, onKeep, onSignOut}: DeviceViewProps) {
  const lease = status.lease;
  const expires = lease?.expiresAt ? new Date(lease.expiresAt).getTime() : null;
  const demo = status.phase === 'demo';
  return <div className="device-bar" role="region" aria-label="This device">
    <p className="device-bar__summary">
      <strong>{status.workspace ?? 'Workspace'}</strong>
      {demo ? ' · demonstration, nothing is saved' : status.syncHeld
        ? status.syncHeldFor === 'power'
          ? ' · waiting for power, syncing only while charging in settings'
          : ' · waiting for Wi-Fi, syncing on mobile data is off in settings'
        : status.syncError
        ? ' · offline, changes sync when you reconnect'
        : status.lastSyncedAt ? ` · synced ${when(status.lastSyncedAt)}` : ' · syncing'}
    </p>
    {lease?.locked && <Alert variant="danger" title="This device has been offline too long">Connect to the internet so it can sync; the workspace opens again once it reaches the server.</Alert>}
    {!lease?.locked && expires !== null && expires - now < LEASE_WARNING_MS && <Alert variant="warning" title={`Connect by ${when(new Date(expires).toISOString())} to keep working offline`}>After that the workspace locks on this device until it syncs.</Alert>}
    {confirmingSignOut
      ? <div className="device-bar__confirm" role="group" aria-label="Confirm sign-out">
          <span>Sign out and delete this device's copy of the workspace?</span>
          <Button size="small" variant="danger" loading={busy} onClick={onSignOut}>Sign out</Button>
          <Button size="small" variant="secondary" onClick={onKeep}>Keep</Button>
        </div>
      : <>
          <Button size="small" variant="secondary" onClick={demo ? onSignOut : onAskSignOut}>{demo ? 'Leave the demonstration' : 'Sign out of this device'}</Button>
          <BatteryUse client={energy} disabled={busy} canShare={status.phase === 'ready'} />
        </>}
  </div>;
}

/** What the member is told when a local workspace request is refused. */
function localMessage(error: DeviceSessionError): string {
  switch (error.code) {
    case 'device.owner_check_declined': return 'The workspace was kept: the device’s owner check did not pass.';
    case 'device.owner_check_unavailable': return 'Deleting needs this device’s owner check. Set a passcode in the device’s settings, then try again.';
    case 'local.files_missing': return 'This workspace’s files are no longer on this device, so it cannot be opened. You can delete it.';
    case 'local.busy': return 'Close the workspace that is open first.';
    case 'device.local_unavailable': return 'Local workspaces are unavailable on this device.';
    case 'local.plugin_unknown': return 'This app does not carry that feature.';
    case 'local.plugin_refused': return 'That feature could not be set up. Check which features are on, then try again.';
    case 'local.not_open': return 'Open the workspace first.';
    default: return error.message.charAt(0).toUpperCase() + error.message.slice(1) + (error.message.endsWith('.') ? '' : '.');
  }
}

const loadingStatus: DeviceStatus = {phase: 'signed_out', notice: null, server: null, workspace: null, member: null, lastSyncedAt: null, syncError: null, lease: null, syncHeld: false, syncHeldFor: null, suggestedAddress: null, remindNoBackup: true, defaultOwnerName: null, localId: null, autoBackup: null, keySharing: null};

/**
 * Shows the app's sign-in until a workspace is open on the device, then the
 * web shell under a bar with its sync state, offline lease and sign-out.
 */
export function DeviceGate({children, client: given, energy: givenEnergy}: {children: ReactNode; client?: DeviceSessionClient; energy?: EnergyClient}) {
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
      if (!controller.signal.aborted && showingFeatures) setFeaturesError('The features could not be read. Try again.');
    });
    return () => controller.abort();
  }, [client, creatingLocal, showingFeatures]);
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
      setError(reason instanceof DeviceSessionError ? reason.message : 'The app could not do that. Try again.');
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  const runLocal = async (action: () => Promise<DeviceStatus>, after?: () => void) => {
    setBusy(true);
    setLocalError(undefined);
    try {
      setStatus(await action());
      after?.();
    } catch (reason) {
      setLocalError(reason instanceof DeviceSessionError ? localMessage(reason) : 'The app could not do that. Try again.');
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
      setFeaturesError(reason instanceof DeviceSessionError ? localMessage(reason) : 'The app could not do that. Try again.');
    } finally {
      setBusy(false);
    }
  };

  if (unavailable) return <main className="device-gate"><section className="device-gate__panel"><Alert variant="danger" title="The app could not start">Close Limiara and open it again.</Alert></section></main>;
  if (!status) return <main className="device-gate" aria-busy="true"><section className="device-gate__panel"><progress aria-label="Opening Limiara" /></section></main>;
  return <DeviceSessionView status={status ?? loadingStatus} address={address} error={error} busy={busy} confirmingSignOut={confirming}
    onAddressChange={setAddress}
    onSignIn={() => {
      if (!address.trim()) { setError('Enter the workspace address from Settings → Devices on the web.'); return; }
      void run(() => client.signIn(address.trim()));
    }}
    onDemo={() => void run(() => client.openDemo())}
    onCancel={() => void run(() => client.signOut())}
    onAskSignOut={() => setConfirming(true)}
    onKeep={() => { setConfirming(false); setConfirmingDelete(undefined); }}
    onSignOut={() => void run(() => client.signOut())}
    locals={locals} localName={localName} localOwner={localOwner} localError={localError}
    creatingLocal={creatingLocal} confirmingDelete={confirmingDelete}
    backupReminder={status.phase === 'local' && status.remindNoBackup && !status.autoBackup?.on && reminded !== status.localId}
    onDismissReminder={() => setReminded(status.localId)}
    onLocalNameChange={setLocalName} onLocalOwnerChange={setLocalOwner}
    onStartCreating={() => { setLocalError(undefined); setCreatingLocal(true); }}
    onStopCreating={() => { setLocalError(undefined); setCreatingLocal(false); }}
    onCreateLocal={() => {
      if (!localName.trim()) { setLocalError('Enter a name for the workspace.'); return; }
      if (!localOwner.trim()) { setLocalError('Enter your name.'); return; }
      // Without the list, the app's own default: every plugin it carries.
      const chosen = plugins?.plugins.map(plugin => plugin.id).filter(id => !unchosen.includes(id));
      void runLocal(() => client.createLocal(localName.trim(), localOwner.trim(), chosen), () => {
        setCreatingLocal(false);
        setLocalName('');
        setUnchosen([]);
      });
    }}
    onOpenLocal={id => void runLocal(() => client.openLocal(id))}
    onAskDelete={id => { setLocalError(undefined); setConfirmingDelete(id); }}
    onDeleteLocal={id => void runLocal(() => client.deleteLocal(id))}
    plugins={plugins} showingFeatures={showingFeatures} featuresError={featuresError}
    chosenPlugins={plugins?.plugins.map(plugin => plugin.id).filter(id => !unchosen.includes(id))}
    onChoosePlugin={(id, chosen) => setUnchosen(current => chosen ? current.filter(item => item !== id) : [...current.filter(item => item !== id), id])}
    onShowFeatures={showing => { setFeaturesError(undefined); setShowingFeatures(showing); }}
    onSetPlugin={(id, enabled) => void setPlugin(id, enabled)}
    backupActions={client} showingBackups={showingBackups} onShowBackups={setShowingBackups}
    showingKey={showingKey} onKeyShown={setShowingKey}
    onRestored={() => void readLocals()}
    onRefresh={() => void refresh()}
    energy={energy}>
    {children}
  </DeviceSessionView>;
}
