// The app's sign-in on a device (ADR 0029), answered by the native shell at
// `/api/device/session` rather than by the server. The browser never
// reaches it: the web signs in with its own session.

import {forgetUnanswered} from '../today/unanswered';
import {forgetWays} from '../today/ways';

export type DevicePhase = 'signed_out' | 'browser' | 'syncing' | 'ready' | 'demo' | 'local' | 'signing_out';

export type DeviceStatus = {
  phase: DevicePhase;
  /** Why the device is signed out, or what just happened. */
  notice: string | null;
  server: string | null;
  workspace: string | null;
  member: string | null;
  lastSyncedAt: string | null;
  /** Why the last sync did not finish; the app keeps retrying. */
  syncError: string | null;
  lease: {expiresAt: string | null; locked: boolean} | null;
  /** Syncing waits, as the member set in the device's settings. */
  syncHeld: boolean;
  /** What a held sync waits for: another network than mobile data, or power. */
  syncHeldFor: SyncHold | null;
  /** The workspace address from the device's settings, to offer at sign-in. */
  suggestedAddress: string | null;
  /** Remind the member there is no backup each time a local workspace opens. */
  remindNoBackup: boolean;
  /** The name from the device's settings that a new local workspace starts with. */
  defaultOwnerName: string | null;
  /** The open local workspace's id. */
  localId: string | null;
  /** The open local workspace's automatic backups; null when none is open. */
  autoBackup: AutoBackupStatus | null;
  /**
   * Whether the open local workspace's backup key is in iCloud Keychain; null when none is open or the device
   * cannot keep keys there.
   */
  keySharing: boolean | null;
};

/** A local workspace's automatic backups to a folder (ADR 0024, "Automatic backups"). */
export type AutoBackupStatus = {
  /** Backups go to a folder. */
  on: boolean;
  /** The folder's name, for display. */
  folderName: string | null;
  lastBackupAt: string | null;
  /** Why the last backup failed, until one succeeds. */
  failure: {at: string; code: string; stopped: boolean} | null;
};

/** What choosing a folder did: the picker can be cancelled. */
export type ChosenBackupFolder = {outcome: 'chosen' | 'cancelled'; autoBackup: AutoBackupStatus};

export type SyncHold = 'mobile_data' | 'power';

/** A workspace that lives only on this device (ADR 0024, "Standalone workspaces"). */
export type LocalWorkspace = {
  id: string;
  name: string;
  ownerName: string;
  createdAt: string;
  openedAt: string | null;
  /** When its last backup was made, by hand or on its own; null or absent when the device knows of none. */
  lastBackupAt?: string | null;
  /** Whether that backup needs an earlier recovery key than the workspace's current one: a fact, and nothing about either key. */
  lastBackupEarlierKey?: boolean;
};

export type LocalWorkspaceList = {
  workspaces: LocalWorkspace[];
  /** The device can ask for its owner check, which every delete passes first. */
  canDelete: boolean;
  /** The device can show its export sheet and file picker, for backups and restore. */
  canExport: boolean;
  /** Why local workspaces cannot be created or opened here, if so. */
  unavailable: string | null;
};

/** A plugin the app carries, and whether it is on in the open local workspace. */
export type LocalPlugin = {id: string; name: string; description: string; descriptions?: Record<string, string>; enabled: boolean};

/** What a plugin adds, in `language`, its parent or else as the plugin wrote it (ADR 0042 §4). */
export function pluginDescription(plugin: LocalPlugin, language: string): string {
  const given = plugin.descriptions ?? {};
  for (let tag = language; tag; tag = tag.slice(0, Math.max(0, tag.lastIndexOf('-')))) {
    if (Object.prototype.hasOwnProperty.call(given, tag)) return given[tag];
  }
  return plugin.description;
}

export type LocalPluginList = {
  plugins: LocalPlugin[];
  /** A local workspace is open, so its plugins can be changed. */
  open: boolean;
};

/** What the export sheet did with an export (ADR 0024, "Export to Files and backup to a folder"). */
export type ExportOutcome = {
  outcome: 'shared' | 'cancelled' | 'unavailable';
  /** Why the sheet could not be shown, when it could not. */
  detail: string | null;
  /** The recovery key of a backup key made by this export, shown once. */
  recoveryKey: string | null;
};

/** A local workspace restored from a backup, closed and ready to open. */
export type RestoredWorkspace = {id: string; name: string; /** The names of the features that are off because no backup holds them. */ featuresOff: string[]};

export class DeviceSessionError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
  }
}

export type DeviceSessionClient = {
  status(signal?: AbortSignal): Promise<DeviceStatus>;
  /** Opens the system browser to sign in to the workspace at `address`. */
  signIn(address: string): Promise<DeviceStatus>;
  openDemo(): Promise<DeviceStatus>;
  /** Cancels a sign-in, signs out and deletes the device's copy, or closes a local workspace. */
  signOut(): Promise<DeviceStatus>;
  localWorkspaces(signal?: AbortSignal): Promise<LocalWorkspaceList>;
  /** Creates a local workspace with the plugins named, or every plugin the app carries when none are given. */
  createLocal(name: string, ownerName: string, plugins?: string[]): Promise<DeviceStatus>;
  /** The plugins the app carries; while a local workspace is open, which are on in it. */
  localPlugins(signal?: AbortSignal): Promise<LocalPluginList>;
  /** Turns plugins on or off in the open local workspace. */
  setLocalPlugins(enabled: Record<string, boolean>): Promise<LocalPluginList>;
  openLocal(id: string): Promise<DeviceStatus>;
  /** Deletes a local workspace after the device's owner check, which the app asks for. */
  deleteLocal(id: string): Promise<DeviceStatus>;
  /** After the owner check, offers an encrypted backup of the open local workspace through the export sheet. */
  exportBackup(): Promise<ExportOutcome>;
  /** After the owner check, offers the open local workspace's records as spreadsheets through the export sheet. */
  exportReadable(): Promise<ExportOutcome>;
  /** After the owner check, makes a new backup key and answers its recovery key, once. */
  newRecoveryKey(): Promise<string>;
  /**
   * Restores a backup the member picks in the device's file picker, or, with `retry`, the one picked
   * before. Answers null when the picker was cancelled.
   */
  restoreBackup(recoveryKey?: string, retry?: boolean): Promise<RestoredWorkspace | null>;
  /** Forgets a backup picked for a restore that waits for its recovery key. */
  forgetPickedBackup(): Promise<void>;
  /**
   * After the owner check, the device's folder picker: the folder chosen gets a backup at once and the
   * open local workspace's automatic backups from then on.
   */
  chooseBackupFolder(): Promise<ChosenBackupFolder>;
  /** Turns automatic backups off; the backups in the folder stay. */
  stopBackups(): Promise<AutoBackupStatus>;
  /**
   * After the owner check, keeps the open local workspace's backup key in iCloud Keychain, so the member's other
   * Apple devices restore its backups without the recovery key. Answers whether it is kept there.
   */
  shareBackupKey(): Promise<boolean>;
  /** Removes the open local workspace's backup key from iCloud Keychain. Answers whether it is still kept there. */
  unshareBackupKey(): Promise<boolean>;
};

export const sessionPath = '/api/device/session';
export const localPath = '/api/device/local';
export const localPluginsPath = '/api/device/local/plugins';
export const localBackupPath = '/api/device/local/backup';
export const localExportPath = '/api/device/local/export';
export const localRecoveryKeyPath = '/api/device/local/recovery-key';
export const localRestorePath = '/api/device/local/restore';
export const localBackupFolderPath = '/api/device/local/backup-folder';
export const localBackupKeySharingPath = '/api/device/local/backup-key-sharing';

/** Whether the page runs inside the native device shell's own origin. */
export function inDeviceShell(location?: Pick<Location, 'protocol' | 'hostname'>): boolean {
  const current = location ?? (typeof window === 'undefined' ? undefined : window.location);
  return current?.protocol === 'limiara:' || current?.hostname === 'limiara.localhost';
}

/** The address of a workspace on this server, for the Devices page. */
export function currentWorkspaceAddress(workspaceId: string): string | undefined {
  if (typeof window === 'undefined' || !workspaceId || inDeviceShell()) return undefined;
  return workspaceAddress(window.location.origin, workspaceId);
}

/** The address members enter in the app: the server and the workspace. */
export function workspaceAddress(origin: string, workspaceId: string): string {
  return `${origin.replace(/\/+$/, '')}/workspaces/${workspaceId}`;
}

type ApiStatus = {
  phase?: unknown; notice?: unknown; server?: unknown; workspace?: unknown; member?: unknown;
  last_synced_at?: unknown; sync_error?: unknown;
  lease?: {expires_at?: unknown; locked?: unknown} | null;
  sync_held?: unknown; sync_held_for?: unknown; suggested_address?: unknown; local_id?: unknown;
  remind_no_backup?: unknown; default_owner_name?: unknown; auto_backup?: unknown; key_sharing?: unknown;
};

type ApiLocal = {id?: unknown; name?: unknown; owner_name?: unknown; created_at?: unknown; opened_at?: unknown; last_backup_at?: unknown; last_backup_earlier_key?: unknown};

const phases: DevicePhase[] = ['signed_out', 'browser', 'syncing', 'ready', 'demo', 'local', 'signing_out'];
const holds: SyncHold[] = ['mobile_data', 'power'];
const text = (value: unknown): string | null => typeof value === 'string' ? value : null;

export function statusFromApi(body: ApiStatus): DeviceStatus {
  const phase = phases.find(item => item === body.phase) ?? 'signed_out';
  return {
    phase,
    notice: text(body.notice),
    server: text(body.server),
    workspace: text(body.workspace),
    member: text(body.member),
    lastSyncedAt: text(body.last_synced_at),
    syncError: text(body.sync_error),
    lease: body.lease ? {expiresAt: text(body.lease.expires_at), locked: body.lease.locked === true} : null,
    syncHeld: body.sync_held === true,
    syncHeldFor: holds.find(item => item === body.sync_held_for) ?? null,
    suggestedAddress: text(body.suggested_address),
    // On unless the device says the member turned it off.
    remindNoBackup: body.remind_no_backup !== false,
    defaultOwnerName: text(body.default_owner_name),
    localId: text(body.local_id),
    autoBackup: autoBackupFromApi(body.auto_backup),
    keySharing: typeof body.key_sharing === 'boolean' ? body.key_sharing : null,
  };
}

export function autoBackupFromApi(value: unknown): AutoBackupStatus | null {
  if (!value || typeof value !== 'object') return null;
  const body = value as Record<string, unknown>;
  const failure = body.failure && typeof body.failure === 'object' ? body.failure as Record<string, unknown> : null;
  const failedAt = text(failure?.at);
  const code = text(failure?.code);
  return {
    on: body.on === true,
    folderName: text(body.folder_name),
    lastBackupAt: text(body.last_backup_at),
    failure: failedAt && code ? {at: failedAt, code, stopped: failure?.stopped === true} : null,
  };
}

const offStatus: AutoBackupStatus = {on: false, folderName: null, lastBackupAt: null, failure: null};

export function localListFromApi(body: {workspaces?: unknown; can_delete?: unknown; can_export?: unknown; unavailable?: unknown}): LocalWorkspaceList {
  const workspaces = Array.isArray(body.workspaces) ? body.workspaces as ApiLocal[] : [];
  return {
    workspaces: workspaces.flatMap(item => {
      const id = text(item.id);
      const name = text(item.name);
      if (!id || !name) return [];
      return [{id, name, ownerName: text(item.owner_name) ?? '', createdAt: text(item.created_at) ?? '', openedAt: text(item.opened_at), lastBackupAt: text(item.last_backup_at), lastBackupEarlierKey: item.last_backup_earlier_key === true}];
    }),
    canDelete: body.can_delete === true,
    canExport: body.can_export === true,
    unavailable: text(body.unavailable),
  };
}

function localPluginsFromApi(body: Record<string, unknown>): LocalPluginList {
  const items = Array.isArray(body.plugins) ? body.plugins as Record<string, unknown>[] : [];
  return {
    plugins: items.flatMap(item => {
      const id = text(item.id);
      if (!id) return [];
      const descriptions = typeof item.descriptions === 'object' && item.descriptions !== null
        ? Object.fromEntries(Object.entries(item.descriptions).filter((entry): entry is [string, string] => typeof entry[1] === 'string'))
        : {};
      return [{id, name: text(item.name) ?? id, description: text(item.description) ?? '', ...(Object.keys(descriptions).length ? {descriptions} : {}), enabled: item.enabled === true}];
    }),
    open: body.open === true,
  };
}

const outcomes: ExportOutcome['outcome'][] = ['shared', 'cancelled', 'unavailable'];

export function exportOutcomeFromApi(body: Record<string, unknown>): ExportOutcome {
  return {
    outcome: outcomes.find(item => item === body.outcome) ?? 'unavailable',
    detail: text(body.detail),
    recoveryKey: text(body.recovery_key),
  };
}

function restoredFromApi(body: Record<string, unknown>): RestoredWorkspace | null {
  const restored = body.restored as Record<string, unknown> | null | undefined;
  const id = text(restored?.id);
  const name = text(restored?.name);
  const off = Array.isArray(restored?.features_off) ? restored.features_off.filter((item): item is string => typeof item === 'string' && item !== '') : [];
  return id && name ? {id, name, featuresOff: off} : null;
}

export function createDeviceSessionClient(fetcher: typeof fetch = fetch): DeviceSessionClient {
  const call = async (path: string, init: RequestInit = {}, signal?: AbortSignal) => {
    const response = await fetcher(path, {...init, signal, headers: {Accept: 'application/json', ...(init.body ? {'Content-Type': 'application/json'} : {})}});
    const body = await response.json().catch(() => ({})) as Record<string, unknown>;
    if (!response.ok) throw new DeviceSessionError(text(body.code) ?? 'device.unavailable', text(body.detail) ?? 'The app could not do that. Try again.');
    return body;
  };
  const send = async (init: RequestInit = {}, signal?: AbortSignal) => statusFromApi(await call(sessionPath, init, signal) as ApiStatus);
  const local = (id: string) => `${localPath}/${encodeURIComponent(id)}`;
  return {
    status: signal => send({}, signal),
    signIn: address => send({method: 'POST', body: JSON.stringify({address})}),
    openDemo: () => send({method: 'POST', body: JSON.stringify({demo: true})}),
    signOut: () => { forgetUnanswered(); forgetWays(); return send({method: 'DELETE'}); },
    localWorkspaces: async signal => localListFromApi(await call(localPath, {}, signal)),
    createLocal: async (name, ownerName, plugins) => statusFromApi(await call(localPath, {method: 'POST', body: JSON.stringify({name, owner_name: ownerName, ...(plugins ? {plugins} : {})})}) as ApiStatus),
    localPlugins: async signal => localPluginsFromApi(await call(localPluginsPath, {}, signal)),
    setLocalPlugins: async enabled => localPluginsFromApi(await call(localPluginsPath, {method: 'PUT', body: JSON.stringify({enabled})})),
    openLocal: async id => statusFromApi(await call(local(id), {method: 'POST'}) as ApiStatus),
    deleteLocal: async id => statusFromApi(await call(local(id), {method: 'DELETE'}) as ApiStatus),
    exportBackup: async () => exportOutcomeFromApi(await call(localBackupPath, {method: 'POST'})),
    exportReadable: async () => exportOutcomeFromApi(await call(localExportPath, {method: 'POST'})),
    newRecoveryKey: async () => {
      const key = text((await call(localRecoveryKeyPath, {method: 'POST'})).recovery_key);
      if (!key) throw new DeviceSessionError('device.unavailable', 'The app could not do that. Try again.');
      return key;
    },
    restoreBackup: async (recoveryKey, retry) => restoredFromApi(await call(localRestorePath, {
      method: 'POST',
      body: JSON.stringify({...(recoveryKey ? {recovery_key: recoveryKey} : {}), ...(retry ? {retry: true} : {})}),
    })),
    forgetPickedBackup: async () => { await call(localRestorePath, {method: 'DELETE'}); },
    chooseBackupFolder: async () => {
      const body = await call(localBackupFolderPath, {method: 'POST'});
      return {outcome: body.outcome === 'chosen' ? 'chosen' : 'cancelled', autoBackup: autoBackupFromApi(body.auto_backup) ?? offStatus};
    },
    stopBackups: async () => autoBackupFromApi((await call(localBackupFolderPath, {method: 'DELETE'})).auto_backup) ?? offStatus,
    shareBackupKey: async () => (await call(localBackupKeySharingPath, {method: 'POST'})).key_sharing === true,
    unshareBackupKey: async () => (await call(localBackupKeySharingPath, {method: 'DELETE'})).key_sharing === true,
  };
}
