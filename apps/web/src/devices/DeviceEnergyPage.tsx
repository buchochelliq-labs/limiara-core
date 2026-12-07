import React, {useCallback, useEffect, useMemo, useRef, useState, type RefObject} from 'react';
import {Alert, Button, EmptyState, Skeleton} from '../components/ui';
import {duration} from '../device/BatteryReports';
import {SharedEnergyApiError, type SharedDay, type SharedDevice, type SharedEnergyClient} from './energy';
import '../objects/objects.css';
import '../device/device.css';

export const deviceEnergyRoute = '/settings/device-energy';

const periods = [7, 30, 90] as const;
type Period = typeof periods[number];
type View = 'action' | 'day';

export type DeviceEnergyLoad =
  | {status: 'loading'}
  | {status: 'ready'; rows: SharedDay[]; next: string | null; loadingMore: boolean; moreFailed: boolean}
  | {status: 'denied'}
  | {status: 'unavailable'};

const platformNames: Record<string, string> = {ios: 'iPhone or iPad', android: 'Android'};

function actionName(name: string): string {
  const words = name.replace(/_/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function count(value: number): string {
  return new Intl.NumberFormat().format(value);
}

function dayLabel(day: string): string {
  const [year, month, date] = day.split('-').map(Number);
  const value = new Date(year ?? 0, (month ?? 1) - 1, date ?? 1);
  return Number.isNaN(value.getTime()) ? day : value.toLocaleDateString(undefined, {weekday: 'short', day: 'numeric', month: 'short', year: 'numeric'});
}

/** A device as the table heads it: what the response carries, and its position when it carries no name. */
type Column = {device: SharedDevice; label: string; detail: string};

function columns(rows: SharedDay[]): Column[] {
  const seen = new Map<string, Column>();
  for (const row of rows) {
    if (seen.has(row.device.id)) continue;
    const label = row.device.name ?? `Device ${seen.size + 1}`;
    const detail = [
      row.device.member ? (row.device.member.name ?? 'Former member') : null,
      row.model || platformNames[row.device.platform] || null,
      row.osVersion || null,
      row.appVersion ? `app ${row.appVersion}` : null,
    ].filter((part): part is string => Boolean(part)).join(' · ');
    seen.set(row.device.id, {device: row.device, label, detail});
  }
  return [...seen.values()];
}

type ActionTotals = {count: number; cpuSeconds: number; weightedSeconds: number; days: number};

/** Each action's runs and processor time on each device over the days loaded, busiest action first. */
function byAction(rows: SharedDay[]): {name: string; total: number; devices: Map<string, ActionTotals>}[] {
  const actions = new Map<string, {name: string; total: number; devices: Map<string, ActionTotals>}>();
  for (const row of rows) {
    for (const action of row.actions) {
      const entry = actions.get(action.name) ?? {name: action.name, total: 0, devices: new Map<string, ActionTotals>()};
      const totals = entry.devices.get(row.device.id) ?? {count: 0, cpuSeconds: 0, weightedSeconds: 0, days: 0};
      totals.count += action.count;
      totals.cpuSeconds += action.cpuSeconds;
      totals.weightedSeconds += action.averageSeconds * action.count;
      totals.days += 1;
      entry.devices.set(row.device.id, totals);
      entry.total += action.cpuSeconds;
      actions.set(action.name, entry);
    }
  }
  return [...actions.values()].sort((left, right) => right.total - left.total || left.name.localeCompare(right.name));
}

/** Each day's rows by device, newest day first. */
function byDay(rows: SharedDay[]): {day: string; devices: Map<string, SharedDay>}[] {
  const days = new Map<string, Map<string, SharedDay>>();
  for (const row of rows) {
    const devices = days.get(row.day) ?? new Map<string, SharedDay>();
    devices.set(row.device.id, row);
    days.set(row.day, devices);
  }
  return [...days.entries()].map(([day, devices]) => ({day, devices})).sort((left, right) => right.day.localeCompare(left.day));
}

function DeviceHead({column}: {column: Column}) {
  return <th scope="col">{column.label}{column.detail && <><br /><small>{column.detail}</small></>}</th>;
}

function ActionTable({rows, devices}: {rows: SharedDay[]; devices: Column[]}) {
  const actions = byAction(rows);
  if (actions.length === 0) return <p className="device-battery__hint">No marked actions ran on the days shared.</p>;
  return <div className="object-table-wrap"><table className="object-table">
    <caption>Each action’s runs and processor time on each device over the days shown, busiest action first</caption>
    <thead><tr><th scope="col">Action</th>{devices.map(column => <DeviceHead key={column.device.id} column={column} />)}</tr></thead>
    <tbody>{actions.map(action => <tr key={action.name}>
      <th scope="row">{actionName(action.name)}</th>
      {devices.map(column => {
        const totals = action.devices.get(column.device.id);
        if (!totals) return <td key={column.device.id}>—</td>;
        const average = totals.count > 0 ? totals.weightedSeconds / totals.count : 0;
        return <td key={column.device.id}>
          {count(totals.count)} {totals.count === 1 ? 'run' : 'runs'}, {duration(totals.cpuSeconds)} processor time
          {average > 0 && <><br /><small>{duration(average)} each on average</small></>}
        </td>;
      })}
    </tr>)}</tbody>
  </table></div>;
}

function DayTable({rows, devices}: {rows: SharedDay[]; devices: Column[]}) {
  return <div className="object-table-wrap"><table className="object-table">
    <caption>Each device’s processor time and time on screen, by day, newest first</caption>
    <thead><tr><th scope="col">Day</th>{devices.map(column => <DeviceHead key={column.device.id} column={column} />)}</tr></thead>
    <tbody>{byDay(rows).map(entry => <tr key={entry.day}>
      <th scope="row">{dayLabel(entry.day)}</th>
      {devices.map(column => {
        const row = entry.devices.get(column.device.id);
        if (!row) return <td key={column.device.id}>—</td>;
        const runs = row.actions.reduce((sum, action) => sum + action.count, 0);
        return <td key={column.device.id}>
          {duration(row.totals.cpuSeconds)} processor time
          <br /><small>{duration(row.totals.foregroundSeconds)} on screen · {count(runs)} marked {runs === 1 ? 'action' : 'actions'}</small>
        </td>;
      })}
    </tr>)}</tbody>
  </table></div>;
}

/**
 * The page as markup, with every state, so tests render it without a browser. Names and labels come from the
 * API and render as text.
 */
export function DeviceEnergyView({load, period, view, headingRef, onNavigate, onPeriod, onView, onRetry, onMore}: {
  load: DeviceEnergyLoad;
  period: Period;
  view: View;
  headingRef?: RefObject<HTMLHeadingElement | null>;
  onNavigate: (route: string) => void;
  onPeriod: (period: Period) => void;
  onView: (view: View) => void;
  onRetry: () => void;
  onMore: () => void;
}) {
  const rows = load.status === 'ready' ? load.rows : [];
  const devices = useMemo(() => columns(rows), [rows]);
  return <div className="content-canvas object-page">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>Settings</a></p>
      <h1 ref={headingRef} tabIndex={-1}>Battery use by device</h1>
      <p>Daily battery summaries that members chose to share from their phones: what the app’s actions cost on each device. Members can stop sharing at any time, which deletes what their phone sent.</p>
    </div></header>
    {load.status === 'denied' && <Alert variant="warning" title="You cannot see the battery use devices shared">Ask an administrator for the permission to read devices’ battery use.</Alert>}
    {load.status !== 'denied' && <div className="device-energy__controls" role="group" aria-label="What to compare">
      <label htmlFor="device-energy-period">Period</label>
      <select id="device-energy-period" value={period} onChange={event => onPeriod(Number(event.target.value) as Period)}>
        {periods.map(days => <option key={days} value={days}>Last {days} days</option>)}
      </select>
      <label htmlFor="device-energy-view">Compare</label>
      <select id="device-energy-view" value={view} onChange={event => onView(event.target.value === 'day' ? 'day' : 'action')}>
        <option value="action">Per action</option>
        <option value="day">Per day</option>
      </select>
    </div>}
    {load.status === 'loading' && <Skeleton label="Loading the battery use devices shared" lines={4} />}
    {load.status === 'unavailable' && <div className="object-page__state"><Alert variant="danger" title="The battery use devices shared could not be loaded">Try again in a moment.</Alert><Button variant="secondary" onClick={onRetry}>Try again</Button></div>}
    {load.status === 'ready' && rows.length === 0 && <EmptyState title="No device has shared its battery use" description="A member turns sharing on in the app, under Battery use; each phone then sends one summary a day." />}
    {load.status === 'ready' && rows.length > 0 && <>
      <p className="device-battery__hint" role="status">{count(rows.length)} daily {rows.length === 1 ? 'summary' : 'summaries'} from {count(devices.length)} {devices.length === 1 ? 'device' : 'devices'}{load.next ? ' so far' : ''}.</p>
      {view === 'action' ? <ActionTable rows={rows} devices={devices} /> : <DayTable rows={rows} devices={devices} />}
      {load.moreFailed && <Alert variant="danger" title="More days could not be loaded">Try again in a moment.</Alert>}
      {load.next && <Button variant="secondary" loading={load.loadingMore} onClick={onMore}>Load more days</Button>}
    </>}
  </div>;
}

/** Settings → Battery use by device: compares the summaries devices shared, per action and per day. */
export function DeviceEnergyPage({client, canRead, onNavigate, headingRef}: {
  client: SharedEnergyClient;
  /** The caller holds `devices.energy.read`; without it nothing is asked of the server. */
  canRead: boolean;
  onNavigate: (route: string) => void;
  headingRef?: RefObject<HTMLHeadingElement | null>;
}) {
  const [load, setLoad] = useState<DeviceEnergyLoad>(canRead ? {status: 'loading'} : {status: 'denied'});
  const [period, setPeriod] = useState<Period>(30);
  const [view, setView] = useState<View>('action');
  const [attempt, setAttempt] = useState(0);
  // The current query's: aborted when the period changes, a retry starts or the page goes, which stops any page of
  // more days asked for under it, so its rows and cursor never land in another query's results.
  const query = useRef<AbortController>(undefined);

  useEffect(() => { document.title = 'Battery use by device - Limiara'; }, []);

  useEffect(() => {
    if (!canRead) {
      setLoad({status: 'denied'});
      return;
    }
    const controller = new AbortController();
    query.current = controller;
    setLoad({status: 'loading'});
    client.page({days: period}, controller.signal)
      .then(page => { if (!controller.signal.aborted) setLoad({status: 'ready', rows: page.data, next: page.next, loadingMore: false, moreFailed: false}); })
      .catch(error => {
        if (controller.signal.aborted) return;
        setLoad({status: error instanceof SharedEnergyApiError && error.reason === 'denied' ? 'denied' : 'unavailable'});
      });
    return () => controller.abort();
  }, [client, canRead, period, attempt]);

  const more = useCallback(async () => {
    if (load.status !== 'ready' || !load.next || load.loadingMore) return;
    const after = load.next;
    const signal = query.current?.signal;
    if (!signal || signal.aborted) return;
    setLoad({...load, loadingMore: true, moreFailed: false});
    try {
      const page = await client.page({days: period, after}, signal);
      if (signal.aborted) return;
      setLoad(current => current.status === 'ready' ? {status: 'ready', rows: [...current.rows, ...page.data], next: page.next, loadingMore: false, moreFailed: false} : current);
    } catch (error) {
      if (signal.aborted) return;
      if (error instanceof SharedEnergyApiError && error.reason === 'denied') setLoad({status: 'denied'});
      else setLoad(current => current.status === 'ready' ? {...current, loadingMore: false, moreFailed: true} : current);
    }
  }, [client, load, period]);

  return <DeviceEnergyView load={load} period={period} view={view} headingRef={headingRef} onNavigate={onNavigate}
    onPeriod={setPeriod} onView={setView} onRetry={() => setAttempt(value => value + 1)} onMore={() => void more()} />;
}
