import React, {useCallback, useEffect, useRef, useState} from 'react';
import {Alert, Button} from '../components/ui';
import {EnergyError, type ActionEnergy, type DiagnosticsReport, type EnergyClient, type EnergyReports, type EnergySharing, type MetricsReport} from './energy';
import {formatLocale} from '../i18n/format';

function day(value: string): string {
  return new Date(value).toLocaleDateString(formatLocale(), {weekday: 'short', day: 'numeric', month: 'short', year: 'numeric'});
}

/** A report's period within its day, for a day with more than one. */
function period(begin: string, end: string): string {
  const time = (value: string) => new Date(value).toLocaleTimeString(formatLocale(), {hour: 'numeric', minute: '2-digit'});
  return `${time(begin)} to ${time(end)}`;
}

/** A duration in seconds, as the member reads it. */
export function duration(seconds: number): string {
  if (seconds < 1) return `${new Intl.NumberFormat(formatLocale(), {maximumFractionDigits: 0}).format(seconds * 1000)} ms`;
  if (seconds < 60) return `${new Intl.NumberFormat(formatLocale(), {maximumFractionDigits: 1}).format(seconds)} s`;
  if (seconds < 3600) return `${new Intl.NumberFormat(formatLocale(), {maximumFractionDigits: 1}).format(seconds / 60)} min`;
  return `${new Intl.NumberFormat(formatLocale(), {maximumFractionDigits: 1}).format(seconds / 3600)} h`;
}

/** An amount of data in bytes, as the member reads it. */
export function size(bytes: number): string {
  const units = ['byte', 'kilobyte', 'megabyte', 'gigabyte'] as const;
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  return new Intl.NumberFormat(formatLocale(), {style: 'unit', unit: units[unit], unitDisplay: 'short', maximumFractionDigits: 1}).format(value);
}

function actionName(name: string): string {
  const words = name.replace(/_/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function plural(count: number, one: string, many: string): string {
  return `${new Intl.NumberFormat(formatLocale()).format(count)} ${count === 1 ? one : many}`;
}

/** What the member is told when the reports could not be exported. */
function exportMessage(error: unknown): string {
  if (error instanceof EnergyError) {
    switch (error.code) {
      case 'device.energy_none_yet': return 'There is nothing to export yet: iOS sends the first report about a day after the app is first used.';
      case 'device.files_unavailable': return 'This device cannot save files from the app.';
      case 'device.energy_not_kept': return 'Only the phone keeps battery reports.';
      default: return 'The reports could not be exported. Try again.';
    }
  }
  return 'The reports could not be exported. Try again.';
}

/** What the member is told when sharing could not be changed. */
function sharingMessage(error: unknown): string {
  if (error instanceof EnergyError) {
    switch (error.code) {
      case 'auth.signed_out': return 'Sign in to a workspace on this phone to share its battery use.';
      case 'device.energy_not_kept': return 'Only the phone keeps battery reports, so only it can share them.';
      case 'device.storage_unavailable': return 'The setting could not be saved on this phone. Try again.';
      default: return 'The setting could not be changed. Try again.';
    }
  }
  return 'The setting could not be changed. Try again.';
}

function sharingState(sharing: EnergySharing): string {
  if (sharing.deletionPending) return 'Sharing is off. What this phone sent is deleted from the workspace as soon as the phone reaches its server.';
  if (!sharing.on) return 'Not shared.';
  if (sharing.sentDays === 0) return 'Shared. The completed days this phone keeps are sent in a moment, then each new day after iOS delivers its report.';
  return `Shared: the workspace holds ${plural(sharing.sentDays, 'day', 'days')} from this phone${sharing.lastSentAt ? `, last sent ${new Date(sharing.lastSentAt).toLocaleString(undefined, {dateStyle: 'medium', timeStyle: 'short'})}` : ''}.`;
}

/** How long after a change the page reads the setting again, to show what the phone sent meanwhile. */
export const sharingRereadMs = 3000;

/**
 * The member's choice to share this phone's daily summaries with the workspace it is signed in to. Shown only
 * where the shell says it can be turned on: a phone signed in to a server workspace.
 */
export function ShareWithWorkspace({client, disabled}: {client: EnergyClient; disabled?: boolean}) {
  const [sharing, setSharing] = useState<EnergySharing>();
  const [readError, setReadError] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string>();

  const read = useCallback((signal?: AbortSignal) => {
    setReadError(false);
    client.sharing(signal)
      .then(answer => { if (!signal?.aborted) setSharing(answer); })
      .catch(() => { if (!signal?.aborted) setReadError(true); });
  }, [client]);

  useEffect(() => {
    const controller = new AbortController();
    read(controller.signal);
    return () => controller.abort();
  }, [read]);

  // The phone answers a change at once and sends or deletes right after: one quiet read a little later shows how
  // that went. A read that fails keeps what is shown, and one answered after a later change is ignored.
  const reread = useRef<ReturnType<typeof setTimeout>>(undefined);
  const changes = useRef(0);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      clearTimeout(reread.current);
    };
  }, []);

  const change = async (on: boolean) => {
    setSaving(true);
    setSaveError(undefined);
    clearTimeout(reread.current);
    const latest = ++changes.current;
    try {
      setSharing(await client.setSharing(on));
      reread.current = setTimeout(() => {
        client.sharing()
          .then(answer => { if (mounted.current && changes.current === latest) setSharing(answer); })
          .catch(() => undefined);
      }, sharingRereadMs);
    } catch (reason) {
      setSaveError(sharingMessage(reason));
    } finally {
      setSaving(false);
    }
  };

  if (readError) {
    return <Alert variant="danger" title="Whether this phone shares its battery use could not be read">
      Try again. <Button size="small" variant="secondary" onClick={() => read()}>Try again</Button>
    </Alert>;
  }
  if (!sharing) return <progress aria-label="Reading whether this phone shares its battery use" />;
  if (!sharing.available) return null;
  return <div className="device-battery__sharing" aria-busy={saving}>
    <label className="device-battery__switch">
      <input type="checkbox" role="switch" checked={sharing.on} disabled={disabled || saving} aria-describedby="device-battery-sharing-hint"
        onChange={event => void change(event.target.checked)} />
      Share with this workspace
    </label>
    <p id="device-battery-sharing-hint" className="device-battery__hint">
      Each day's summary goes to the workspace's administrators: the day's totals and each action's runs and times, with the phone's model, iOS version and app version, never a record, a name or what iOS sent; turning it off deletes everything this phone sent.
    </p>
    <p className="device-battery__hint" role="status">{saving ? 'Saving…' : sharingState(sharing)}</p>
    {!saving && sharing.problem && (sharing.on || sharing.deletionPending) && <p className="device-battery__hint">
      {sharing.on ? 'The last summaries could not be sent; the app tries again after a later sync.' : 'The server could not be reached yet; the app asks again after a later sync.'}
    </p>}
    {saveError && <p className="device-gate__error" role="alert">{saveError}</p>}
  </div>;
}

function Actions({actions}: {actions: ActionEnergy[]}) {
  if (actions.length === 0) return <p className="device-battery__hint">No marked actions ran that day.</p>;
  const sorted = [...actions].sort((left, right) => right.cpuSeconds - left.cpuSeconds);
  return <div className="device-battery__table">
    <table>
      <caption>By action, most processor time first</caption>
      <thead>
        <tr><th scope="col">Action</th><th scope="col">Runs</th><th scope="col">Processor time</th><th scope="col">Written</th><th scope="col">Average time</th></tr>
      </thead>
      <tbody>
        {sorted.map(action => <tr key={action.name}>
          <th scope="row">{actionName(action.name)}</th>
          <td>{new Intl.NumberFormat(formatLocale()).format(action.count)}</td>
          <td>{duration(action.cpuSeconds)}</td>
          <td>{size(action.writtenBytes)}</td>
          <td>{action.averageSeconds > 0 ? duration(action.averageSeconds) : '—'}</td>
        </tr>)}
      </tbody>
    </table>
  </div>;
}

function Diagnostics({report}: {report: DiagnosticsReport}) {
  const counts = [
    report.hangs > 0 && plural(report.hangs, 'hang', 'hangs'),
    report.crashes > 0 && plural(report.crashes, 'crash', 'crashes'),
    report.cpuExceptions > 0 && plural(report.cpuExceptions, 'processor limit reached', 'processor limits reached'),
    report.diskWriteExceptions > 0 && plural(report.diskWriteExceptions, 'storage write limit reached', 'storage write limits reached'),
  ].filter((count): count is string => Boolean(count));
  if (counts.length === 0) return null;
  return <p className="device-battery__diagnostics">Diagnostics: {counts.join(', ')}.</p>;
}

function Day({metrics: reports, diagnostics}: {metrics: MetricsReport[]; diagnostics: DiagnosticsReport[]}) {
  const begin = reports[0]?.begin ?? diagnostics[0]?.begin ?? '';
  return <li className="device-battery__day">
    <h3>{day(begin)}</h3>
    {reports.map((metrics, index) => <React.Fragment key={`metrics-${index}`}>
      {reports.length > 1 && <h4>{period(metrics.begin, metrics.end)}</h4>}
      <dl className="device-battery__totals">
        <div><dt>Processor time</dt><dd>{duration(metrics.cpuSeconds)}</dd></div>
        <div><dt>On screen</dt><dd>{duration(metrics.foregroundSeconds)}</dd></div>
        <div><dt>In the background</dt><dd>{duration(metrics.backgroundSeconds)}</dd></div>
        <div><dt>Written to storage</dt><dd>{size(metrics.writtenBytes)}</dd></div>
        <div><dt>Wi-Fi data</dt><dd>{size(metrics.wifiBytes)}</dd></div>
        <div><dt>Mobile data</dt><dd>{size(metrics.cellularBytes)}</dd></div>
      </dl>
      <Actions actions={metrics.actions} />
      {metrics.appVersion && <p className="device-battery__hint">App version {metrics.appVersion}</p>}
    </React.Fragment>)}
    {diagnostics.map((report, index) => <Diagnostics key={`diagnostics-${index}`} report={report} />)}
  </li>;
}

/** The local calendar day a period began on, as a key that sorts in time order. */
function localDay(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (part: number) => String(part).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** The reports grouped by the local day each began, newest first, each day's reports newest first. */
function days(reports: EnergyReports['reports']): {key: string; metrics: MetricsReport[]; diagnostics: DiagnosticsReport[]}[] {
  const grouped = new Map<string, {key: string; metrics: MetricsReport[]; diagnostics: DiagnosticsReport[]}>();
  for (const report of reports) {
    const key = localDay(report.begin);
    const entry = grouped.get(key) ?? {key, metrics: [], diagnostics: []};
    if (report.kind === 'metrics') entry.metrics.push(report);
    else entry.diagnostics.push(report);
    grouped.set(key, entry);
  }
  const newest = (left: {begin: string}, right: {begin: string}) => right.begin.localeCompare(left.begin);
  return [...grouped.values()]
    .map(entry => ({...entry, metrics: entry.metrics.sort(newest), diagnostics: entry.diagnostics.sort(newest)}))
    .sort((left, right) => right.key.localeCompare(left.key));
}

/**
 * The battery reports the phone keeps: each day's measurements from iOS, and how much of them each kind of
 * action took, with an export of them all through the export sheet.
 */
export function BatteryReports({client, onDone, canShare}: {client: EnergyClient; onDone: () => void; canShare?: boolean}) {
  const [reports, setReports] = useState<EnergyReports>();
  const [error, setError] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exported, setExported] = useState<string>();
  const [exportError, setExportError] = useState<string>();

  const read = useCallback((signal?: AbortSignal) => {
    setError(false);
    client.reports(signal)
      .then(answer => { if (!signal?.aborted) setReports(answer); })
      .catch(() => { if (!signal?.aborted) setError(true); });
  }, [client]);

  useEffect(() => {
    const controller = new AbortController();
    read(controller.signal);
    return () => controller.abort();
  }, [read]);

  const exportReports = async () => {
    setExporting(true);
    setExported(undefined);
    setExportError(undefined);
    try {
      const answer = await client.exportReports();
      if (answer.outcome === 'shared') setExported(`Exported ${plural(answer.reports, 'report', 'reports')}.`);
      else if (answer.outcome === 'cancelled') setExported('The export was cancelled.');
      else setExportError(answer.detail ? `The reports were not exported: ${answer.detail}.` : 'The reports were not exported. Try again.');
    } catch (reason) {
      setExportError(exportMessage(reason));
    } finally {
      setExporting(false);
    }
  };

  const listed = reports ? days(reports.reports) : [];
  return <section className="device-battery" aria-labelledby="device-battery-title" aria-busy={!reports && !error}>
    <h2 id="device-battery-title">Battery use</h2>
    <p className="device-battery__hint">
      iOS measures what the app uses and reports it about once a day. The reports stay on this device
      {reports?.keepDays ? ` for ${reports.keepDays} days` : ''}, hold measurements and what kind of phone and app made them, never a workspace or a record, and leave it only when you export them{canShare ? ' or share them with this workspace' : ''}.
    </p>
    {canShare && <ShareWithWorkspace client={client} />}
    {error && <Alert variant="danger" title="The battery reports could not be read">
      Try again. <Button size="small" variant="secondary" onClick={() => read()}>Try again</Button>
    </Alert>}
    {!reports && !error && <progress aria-label="Reading the battery reports" />}
    {reports && !reports.available && <Alert variant="info" title="Battery reports are kept on iPhone">This device does not keep them.</Alert>}
    {reports?.available && listed.length === 0 && <p>No reports yet: iOS sends the first one about a day after the app is first used.</p>}
    {reports?.available && listed.length > 0 && <>
      <div className="device-battery__actions">
        <Button size="small" variant="secondary" loading={exporting} onClick={() => void exportReports()}>Export the reports…</Button>
      </div>
      {exported && <p role="status">{exported}</p>}
      {exportError && <p className="device-gate__error" role="alert">{exportError}</p>}
      <ol className="device-battery__days">
        {listed.map(entry => <Day key={entry.key} metrics={entry.metrics} diagnostics={entry.diagnostics} />)}
      </ol>
    </>}
    <Button size="small" variant="secondary" onClick={onDone}>Done</Button>
  </section>;
}

/** A button that shows or hides the battery reports, where the app runs in the device shell. */
export function BatteryUse({client, disabled, canShare}: {client?: EnergyClient; disabled?: boolean; canShare?: boolean}) {
  const [showing, setShowing] = useState(false);
  if (!client) return null;
  return <>
    <Button size="small" variant="secondary" aria-expanded={showing} onClick={() => setShowing(!showing)} disabled={disabled}>Battery use</Button>
    {showing && <BatteryReports client={client} canShare={canShare} onDone={() => setShowing(false)} />}
  </>;
}
