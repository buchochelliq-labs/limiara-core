// The app's sign-in on a device (ADR 0029), answered by the native shell at
// `/api/device/session` rather than by the server. The browser never
// reaches it: the web signs in with its own session.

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
};

export type SyncHold = 'mobile_data' | 'power';

/** A workspace that lives only on this device (ADR 0024, "Standalone workspaces"). */
export type LocalWorkspace = {
  id: string;
  name: string;
  ownerName: string;
  createdAt: string;
  openedAt: string | null;
};

export type LocalWorkspaceList = {
  workspaces: LocalWorkspace[];
  /** The device can ask for its owner check, which every delete passes first. */
  canDelete: boolean;
  /** Why local workspaces cannot be created or opened here, if so. */
  unavailable: string | null;
};

/** A plugin the app carries, and whether it is on in the open local workspace. */
export type LocalPlugin = {id: string; name: string; description: string; enabled: boolean};

export type LocalPluginList = {
  plugins: LocalPlugin[];
  /** A local workspace is open, so its plugins can be changed. */
  open: boolean;
};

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
};

export const sessionPath = '/api/device/session';
export const localPath = '/api/device/local';
export const localPluginsPath = '/api/device/local/plugins';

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
  remind_no_backup?: unknown; default_owner_name?: unknown;
};

type ApiLocal = {id?: unknown; name?: unknown; owner_name?: unknown; created_at?: unknown; opened_at?: unknown};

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
  };
}

export function localListFromApi(body: {workspaces?: unknown; can_delete?: unknown; unavailable?: unknown}): LocalWorkspaceList {
  const workspaces = Array.isArray(body.workspaces) ? body.workspaces as ApiLocal[] : [];
  return {
    workspaces: workspaces.flatMap(item => {
      const id = text(item.id);
      const name = text(item.name);
      if (!id || !name) return [];
      return [{id, name, ownerName: text(item.owner_name) ?? '', createdAt: text(item.created_at) ?? '', openedAt: text(item.opened_at)}];
    }),
    canDelete: body.can_delete === true,
    unavailable: text(body.unavailable),
  };
}

function localPluginsFromApi(body: Record<string, unknown>): LocalPluginList {
  const items = Array.isArray(body.plugins) ? body.plugins as Record<string, unknown>[] : [];
  return {
    plugins: items.flatMap(item => {
      const id = text(item.id);
      if (!id) return [];
      return [{id, name: text(item.name) ?? id, description: text(item.description) ?? '', enabled: item.enabled === true}];
    }),
    open: body.open === true,
  };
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
    signOut: () => send({method: 'DELETE'}),
    localWorkspaces: async signal => localListFromApi(await call(localPath, {}, signal)),
    createLocal: async (name, ownerName, plugins) => statusFromApi(await call(localPath, {method: 'POST', body: JSON.stringify({name, owner_name: ownerName, ...(plugins ? {plugins} : {})})}) as ApiStatus),
    localPlugins: async signal => localPluginsFromApi(await call(localPluginsPath, {}, signal)),
    setLocalPlugins: async enabled => localPluginsFromApi(await call(localPluginsPath, {method: 'PUT', body: JSON.stringify({enabled})})),
    openLocal: async id => statusFromApi(await call(local(id), {method: 'POST'}) as ApiStatus),
    deleteLocal: async id => statusFromApi(await call(local(id), {method: 'DELETE'}) as ApiStatus),
  };
}
