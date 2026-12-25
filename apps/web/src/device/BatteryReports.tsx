import React, {useCallback, useEffect, useRef, useState} from 'react';
import {Alert, Button} from '../components/ui';
import {activeText, useT} from '../i18n';
import {actionName} from './actionNames';
import {EnergyError, type ActionEnergy, type DiagnosticsReport, type EnergyClient, type EnergyReports, type EnergySharing, type MetricsReport} from './energy';
import {formatLocale} from '../i18n/format';

function day(value: string): string {
  return new Date(value).toLocaleDateString(formatLocale(), {weekday: 'short', day: 'numeric', month: 'short', year: 'numeric'});
}

/** A report's period within its day, for a day with more than one. */
function period(begin: string, end: string): string {
  const time = (value: string) => new Date(value).toLocaleTimeString(formatLocale(), {hour: 'numeric', minute: '2-digit'});
  return activeText('device.energy.period', {start: time(begin), end: time(end)});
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

/** What the member is told when the reports could not be exported. */
function exportMessage(error: unknown): string {
  if (error instanceof EnergyError) {
    switch (error.code) {
      case 'device.energy_none_yet': return activeText('device.energy.export.none_yet');
      case 'device.files_unavailable': return activeText('device.energy.export.no_files');
      case 'device.energy_not_kept': return activeText('device.energy.export.phone_only');
      default: return activeText('device.energy.export.failed');
    }
  }
  return activeText('device.energy.export.failed');
}

/** What the member is told when sharing could not be changed. */
function sharingMessage(error: unknown): string {
  if (error instanceof EnergyError) {
    switch (error.code) {
      case 'auth.signed_out': return activeText('device.energy.sharing.signed_out');
      case 'device.energy_not_kept': return activeText('device.energy.sharing.phone_only');
      case 'device.storage_unavailable': return activeText('device.energy.sharing.not_saved');
      default: return activeText('device.energy.sharing.not_changed');
    }
  }
  return activeText('device.energy.sharing.not_changed');
}

function sharingState(sharing: EnergySharing): string {
  if (sharing.deletionPending) return activeText('device.energy.sharing.deleting');
  if (!sharing.on) return activeText('device.energy.sharing.off');
  if (sharing.sentDays === 0) return activeText('device.energy.sharing.on_none_yet');
  if (!sharing.lastSentAt) return activeText('device.energy.sharing.on', {days: sharing.sentDays});
  return activeText('device.energy.sharing.on_last', {
    days: sharing.sentDays,
    when: new Date(sharing.lastSentAt).toLocaleString(formatLocale(), {dateStyle: 'medium', timeStyle: 'short'}),
  });
}

/** How long after a change the page reads the setting again, to show what the phone sent meanwhile. */
export const sharingRereadMs = 3000;

/**
 * The member's choice to share this phone's daily summaries with the workspace it is signed in to. Shown only
 * where the shell says it can be turned on: a phone signed in to a server workspace.
 */
export function ShareWithWorkspace({client, disabled}: {client: EnergyClient; disabled?: boolean}) {
  const t = useT();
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
    return <Alert variant="danger" title={t('device.energy.sharing.read_failed')}>
      {t('device.energy.try_again')} <Button size="small" variant="secondary" onClick={() => read()}>{t('common.try_again')}</Button>
    </Alert>;
  }
  if (!sharing) return <progress aria-label={t('device.energy.sharing.reading')} />;
  if (!sharing.available) return null;
  return <div className="device-battery__sharing" aria-busy={saving}>
    <label className="device-battery__switch">
      <input type="checkbox" role="switch" checked={sharing.on} disabled={disabled || saving} aria-describedby="device-battery-sharing-hint"
        onChange={event => void change(event.target.checked)} />
      {t('device.energy.sharing.switch')}
    </label>
    <p id="device-battery-sharing-hint" className="device-battery__hint">
      {t('device.energy.sharing.hint')}
    </p>
    <p className="device-battery__hint" role="status">{saving ? t('device.energy.saving') : sharingState(sharing)}</p>
    {!saving && sharing.problem && (sharing.on || sharing.deletionPending) && <p className="device-battery__hint">
      {sharing.on ? t('device.energy.sharing.send_problem') : t('device.energy.sharing.delete_problem')}
    </p>}
    {saveError && <p className="device-gate__error" role="alert">{saveError}</p>}
  </div>;
}

function Actions({actions}: {actions: ActionEnergy[]}) {
  const t = useT();
  if (actions.length === 0) return <p className="device-battery__hint">{t('device.energy.actions.none')}</p>;
  const sorted = [...actions].sort((left, right) => right.cpuSeconds - left.cpuSeconds);
  return <div className="device-battery__table">
    <table>
      <caption>{t('device.energy.actions.caption')}</caption>
      <thead>
        <tr><th scope="col">{t('device_energy.action')}</th><th scope="col">{t('device.energy.runs')}</th><th scope="col">{t('device.energy.processor')}</th><th scope="col">{t('device.energy.written')}</th><th scope="col">{t('device.energy.average')}</th></tr>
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
  const t = useT();
  const counts = [
    report.hangs > 0 && t('device.energy.hangs', {count: report.hangs}),
    report.crashes > 0 && t('device.energy.crashes', {count: report.crashes}),
    report.cpuExceptions > 0 && t('device.energy.processor_limits', {count: report.cpuExceptions}),
    report.diskWriteExceptions > 0 && t('device.energy.write_limits', {count: report.diskWriteExceptions}),
  ].filter((count): count is string => Boolean(count));
  if (counts.length === 0) return null;
  return <p className="device-battery__diagnostics">{t('device.energy.diagnostics', {list: counts.join(', ')})}</p>;
}

function Day({metrics: reports, diagnostics}: {metrics: MetricsReport[]; diagnostics: DiagnosticsReport[]}) {
  const t = useT();
  const begin = reports[0]?.begin ?? diagnostics[0]?.begin ?? '';
  return <li className="device-battery__day">
    <h3>{day(begin)}</h3>
    {reports.map((metrics, index) => <React.Fragment key={`metrics-${index}`}>
      {reports.length > 1 && <h4>{period(metrics.begin, metrics.end)}</h4>}
      <dl className="device-battery__totals">
        <div><dt>{t('device.energy.processor')}</dt><dd>{duration(metrics.cpuSeconds)}</dd></div>
        <div><dt>{t('device.energy.on_screen')}</dt><dd>{duration(metrics.foregroundSeconds)}</dd></div>
        <div><dt>{t('device.energy.background')}</dt><dd>{duration(metrics.backgroundSeconds)}</dd></div>
        <div><dt>{t('device.energy.storage')}</dt><dd>{size(metrics.writtenBytes)}</dd></div>
        <div><dt>{t('device.energy.wifi')}</dt><dd>{size(metrics.wifiBytes)}</dd></div>
        <div><dt>{t('device.energy.mobile')}</dt><dd>{size(metrics.cellularBytes)}</dd></div>
      </dl>
      <Actions actions={metrics.actions} />
      {metrics.appVersion && <p className="device-battery__hint">{t('device.energy.app_version', {version: metrics.appVersion})}</p>}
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
export function BatteryReports({client, onDone, canShare, titleId}: {
  client: EnergyClient;
  /** Shows a Done button that hides the reports. */
  onDone?: () => void;
  canShare?: boolean;
  /** The heading the reports sit under, as on a settings page; without it they carry their own. */
  titleId?: string;
}) {
  const t = useT();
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
      if (answer.outcome === 'shared') setExported(t('device.energy.exported', {count: answer.reports}));
      else if (answer.outcome === 'cancelled') setExported(t('device.energy.export.cancelled'));
      else setExportError(answer.detail ? t('device.energy.export.not_done_detail', {detail: answer.detail}) : t('device.energy.export.not_done'));
    } catch (reason) {
      setExportError(exportMessage(reason));
    } finally {
      setExporting(false);
    }
  };

  const listed = reports ? days(reports.reports) : [];
  return <section className="device-battery" aria-labelledby={titleId ?? 'device-battery-title'} aria-busy={!reports && !error}>
    {!titleId && <h2 id="device-battery-title">{t('device.battery.gauge_label')}</h2>}
    <p className="device-battery__hint">
      {reports?.keepDays
        ? t('device.energy.intro_days', {days: reports.keepDays, shared: canShare ? 'yes' : 'no'})
        : t('device.energy.intro', {shared: canShare ? 'yes' : 'no'})}
    </p>
    {canShare && <ShareWithWorkspace client={client} />}
    {error && <Alert variant="danger" title={t('device.energy.read_failed')}>
      {t('device.energy.try_again')} <Button size="small" variant="secondary" onClick={() => read()}>{t('common.try_again')}</Button>
    </Alert>}
    {!reports && !error && <progress aria-label={t('device.battery.reading')} />}
    {reports && !reports.available && <Alert variant="info" title={t('device.energy.iphone_only_title')}>{t('device.energy.iphone_only')}</Alert>}
    {reports?.available && listed.length === 0 && <p>{t('device.energy.none_yet')}</p>}
    {reports?.available && listed.length > 0 && <>
      <div className="device-battery__actions">
        <Button size="small" variant="secondary" loading={exporting} onClick={() => void exportReports()}>{t('device.energy.export')}</Button>
      </div>
      {exported && <p role="status">{exported}</p>}
      {exportError && <p className="device-gate__error" role="alert">{exportError}</p>}
      <ol className="device-battery__days">
        {listed.map(entry => <Day key={entry.key} metrics={entry.metrics} diagnostics={entry.diagnostics} />)}
      </ol>
    </>}
    {onDone && <Button size="small" variant="secondary" onClick={onDone}>{t('common.done')}</Button>}
  </section>;
}
