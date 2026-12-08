// The app's battery reports (ADR 0024; docs/operations/battery.md), answered
// by the native shell at `/api/device/energy`: what iOS measured each day
// for the app, and how much of it each kind of action took. They are the
// device's, hold measurements only, and leave it only through the export
// sheet, or as daily summaries the member chose to share with the workspace
// they are signed in to (`/api/device/energy/sharing`).

export const energyPath = '/api/device/energy';
export const energyExportPath = '/api/device/energy/export';
export const energySharingPath = '/api/device/energy/sharing';

/** What one kind of action took in a day: its runs and their totals. */
export type ActionEnergy = {
  name: string;
  count: number;
  cpuSeconds: number;
  writtenBytes: number;
  averageSeconds: number;
};

/** A day's measurements, as iOS reported them. */
export type MetricsReport = {
  kind: 'metrics';
  begin: string;
  end: string;
  appVersion: string;
  cpuSeconds: number;
  foregroundSeconds: number;
  backgroundSeconds: number;
  writtenBytes: number;
  wifiBytes: number;
  cellularBytes: number;
  actions: ActionEnergy[];
};

/** A day's diagnostics, kept as counts only. */
export type DiagnosticsReport = {
  kind: 'diagnostics';
  begin: string;
  end: string;
  cpuExceptions: number;
  diskWriteExceptions: number;
  hangs: number;
  crashes: number;
};

export type EnergyReport = MetricsReport | DiagnosticsReport;

export type EnergyReports = {
  /** The device keeps reports: only the phone does. */
  available: boolean;
  keepDays: number;
  reports: EnergyReport[];
};

export type EnergyExport = {
  outcome: 'shared' | 'cancelled' | 'unavailable';
  /** Why the sheet could not be shown, when it could not. */
  detail: string | null;
  /** How many reports the file held. */
  reports: number;
};

/** Whether this device shares its daily summaries with the workspace it is signed in to. */
export type EnergySharing = {
  /** Sharing can be turned on: a server workspace is open on a phone. */
  available: boolean;
  on: boolean;
  /** Sharing was turned off and the server has not yet deleted what was sent. */
  deletionPending: boolean;
  /** How many days the server holds from this device. */
  sentDays: number;
  lastSentAt: string | null;
  /** The stable code of the last failure, until an attempt works. */
  problem: string | null;
};

export class EnergyError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
  }
}

export type EnergyClient = {
  reports(signal?: AbortSignal): Promise<EnergyReports>;
  /** Writes every report, with what iOS sent, to one file and offers it through the export sheet. */
  exportReports(): Promise<EnergyExport>;
  sharing(signal?: AbortSignal): Promise<EnergySharing>;
  /** Turns sharing on (sending the days the server lacks) or off (deleting what was sent). */
  setSharing(on: boolean): Promise<EnergySharing>;
};

/** A count or measurement, or 0: the shell's numbers are untrusted data, never shown raw. */
function amount(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

function text(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

function actionFromApi(value: unknown): ActionEnergy | null {
  const body = record(value);
  const name = text(body.name);
  if (!name) return null;
  return {
    name,
    count: amount(body.count),
    cpuSeconds: amount(body.cpu_seconds),
    writtenBytes: amount(body.written_bytes),
    averageSeconds: amount(body.average_seconds),
  };
}

/** One report, or null for a kind this version does not know or one without its period. */
export function reportFromApi(value: unknown): EnergyReport | null {
  const body = record(value);
  const begin = text(body.begin);
  if (!begin || Number.isNaN(new Date(begin).getTime())) return null;
  const end = text(body.end) ?? begin;
  if (body.kind === 'metrics') {
    return {
      kind: 'metrics',
      begin,
      end,
      appVersion: text(body.app_version) ?? '',
      cpuSeconds: amount(body.cpu_seconds),
      foregroundSeconds: amount(body.foreground_seconds),
      backgroundSeconds: amount(body.background_seconds),
      writtenBytes: amount(body.written_bytes),
      wifiBytes: amount(body.wifi_up_bytes) + amount(body.wifi_down_bytes),
      cellularBytes: amount(body.cellular_up_bytes) + amount(body.cellular_down_bytes),
      actions: (Array.isArray(body.actions) ? body.actions : [])
        .map(actionFromApi)
        .filter((action): action is ActionEnergy => action !== null),
    };
  }
  if (body.kind === 'diagnostics') {
    return {
      kind: 'diagnostics',
      begin,
      end,
      cpuExceptions: amount(body.cpu_exceptions),
      diskWriteExceptions: amount(body.disk_write_exceptions),
      hangs: amount(body.hangs),
      crashes: amount(body.crashes),
    };
  }
  return null;
}

export function energyReportsFromApi(value: unknown): EnergyReports {
  const body = record(value);
  return {
    available: body.available === true,
    keepDays: amount(body.keep_days),
    reports: (Array.isArray(body.reports) ? body.reports : [])
      .map(reportFromApi)
      .filter((report): report is EnergyReport => report !== null)
      .sort((left, right) => right.begin.localeCompare(left.begin)),
  };
}

const outcomes = ['shared', 'cancelled', 'unavailable'] as const;

export function energyExportFromApi(value: unknown): EnergyExport {
  const body = record(value);
  return {
    outcome: outcomes.find(item => item === body.outcome) ?? 'unavailable',
    detail: text(body.detail),
    reports: amount(body.reports),
  };
}

export function energySharingFromApi(value: unknown): EnergySharing {
  const body = record(value);
  const lastSentAt = text(body.last_sent_at);
  return {
    available: body.available === true,
    on: body.on === true,
    deletionPending: body.deletion_pending === true,
    sentDays: Math.floor(amount(body.sent_days)),
    lastSentAt: lastSentAt && !Number.isNaN(new Date(lastSentAt).getTime()) ? lastSentAt : null,
    problem: text(body.problem),
  };
}

export function createEnergyClient(fetcher: typeof fetch = fetch): EnergyClient {
  const call = async (path: string, init: RequestInit = {}, signal?: AbortSignal) => {
    const headers: Record<string, string> = {Accept: 'application/json'};
    if (init.body !== undefined) headers['Content-Type'] = 'application/json';
    const response = await fetcher(path, {...init, signal, headers});
    const body = record(await response.json().catch(() => ({})));
    if (!response.ok) throw new EnergyError(text(body.code) ?? 'device.unavailable', text(body.detail) ?? 'The app could not do that. Try again.');
    return body;
  };
  return {
    reports: async signal => energyReportsFromApi(await call(energyPath, {}, signal)),
    exportReports: async () => energyExportFromApi(await call(energyExportPath, {method: 'POST'})),
    sharing: async signal => energySharingFromApi(await call(energySharingPath, {}, signal)),
    setSharing: async on => energySharingFromApi(await call(energySharingPath, {method: 'PUT', body: JSON.stringify({on})})),
  };
}
