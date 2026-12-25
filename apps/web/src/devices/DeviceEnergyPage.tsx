import React, {useCallback, useEffect, useMemo, useRef, useState, type RefObject} from 'react';
import {Alert, Button, EmptyState, Skeleton} from '../components/ui';
import {activeText, useT} from '../i18n';
import {formatLocale} from '../i18n/format';
import {actionName} from '../device/actionNames';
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

function platformName(platform: string): string | null {
  return platform === 'ios' ? activeText('device_energy.platform.ios') : platform === 'android' ? 'Android' : null;
}

function dayLabel(day: string): string {
  const [year, month, date] = day.split('-').map(Number);
  const value = new Date(year ?? 0, (month ?? 1) - 1, date ?? 1);
  return Number.isNaN(value.getTime()) ? day : value.toLocaleDateString(formatLocale(), {weekday: 'short', day: 'numeric', month: 'short', year: 'numeric'});
}

/** A device as the table heads it: what the response carries, and its position when it carries no name. */
type Column = {device: SharedDevice; label: string; detail: string};

function columns(rows: SharedDay[]): Column[] {
  const seen = new Map<string, Column>();
  for (const row of rows) {
    if (seen.has(row.device.id)) continue;
    const label = row.device.name ?? activeText('device_energy.unnamed', {number: seen.size + 1});
    const detail = [
      row.device.member ? (row.device.member.name ?? activeText('common.former_member')) : null,
      row.model || platformName(row.device.platform),
      row.osVersion || null,
      row.appVersion ? activeText('device_energy.app', {version: row.appVersion}) : null,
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
  const t = useT();
  const actions = byAction(rows);
  if (actions.length === 0) return <p className="device-battery__hint">{t('device_energy.actions.none')}</p>;
  return <div className="object-table-wrap"><table className="object-table">
    <caption>{t('device_energy.actions.caption')}</caption>
    <thead><tr><th scope="col">{t('device_energy.action')}</th>{devices.map(column => <DeviceHead key={column.device.id} column={column} />)}</tr></thead>
    <tbody>{actions.map(action => <tr key={action.name}>
      <th scope="row">{actionName(action.name)}</th>
      {devices.map(column => {
        const totals = action.devices.get(column.device.id);
        if (!totals) return <td key={column.device.id}>—</td>;
        const average = totals.count > 0 ? totals.weightedSeconds / totals.count : 0;
        return <td key={column.device.id}>
          {t('device_energy.cell.runs', {count: totals.count, time: duration(totals.cpuSeconds)})}
          {average > 0 && <><br /><small>{t('device_energy.cell.average', {time: duration(average)})}</small></>}
        </td>;
      })}
    </tr>)}</tbody>
  </table></div>;
}

function DayTable({rows, devices}: {rows: SharedDay[]; devices: Column[]}) {
  const t = useT();
  return <div className="object-table-wrap"><table className="object-table">
    <caption>{t('device_energy.days.caption')}</caption>
    <thead><tr><th scope="col">{t('device_energy.day')}</th>{devices.map(column => <DeviceHead key={column.device.id} column={column} />)}</tr></thead>
    <tbody>{byDay(rows).map(entry => <tr key={entry.day}>
      <th scope="row">{dayLabel(entry.day)}</th>
      {devices.map(column => {
        const row = entry.devices.get(column.device.id);
        if (!row) return <td key={column.device.id}>—</td>;
        const runs = row.actions.reduce((sum, action) => sum + action.count, 0);
        return <td key={column.device.id}>
          {t('device_energy.cell.processor', {time: duration(row.totals.cpuSeconds)})}
          <br /><small>{t('device_energy.cell.screen', {time: duration(row.totals.foregroundSeconds), count: runs})}</small>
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
  const t = useT();
  // `t` is new with each language, and an unnamed device's heading holds words.
  const devices = useMemo(() => columns(rows), [rows, t]);
  return <div className="content-canvas object-page">
    <header className="page-header"><div>
      <p className="page-header__breadcrumb"><a href="/settings" onClick={event => { event.preventDefault(); onNavigate('/settings'); }}>{t('settings.title')}</a></p>
      <h1 ref={headingRef} tabIndex={-1}>{t('settings.device_energy.title')}</h1>
      <p>{t('device_energy.intro')}</p>
    </div></header>
    {load.status === 'denied' && <Alert variant="warning" title={t('device_energy.denied_title')}>{t('device_energy.denied')}</Alert>}
    {load.status !== 'denied' && <div className="device-energy__controls" role="group" aria-label={t('device_energy.controls')}>
      <label htmlFor="device-energy-period">{t('device_energy.period')}</label>
      <select id="device-energy-period" value={period} onChange={event => onPeriod(Number(event.target.value) as Period)}>
        {periods.map(days => <option key={days} value={days}>{t('device_energy.last_days', {days})}</option>)}
      </select>
      <label htmlFor="device-energy-view">{t('device_energy.compare')}</label>
      <select id="device-energy-view" value={view} onChange={event => onView(event.target.value === 'day' ? 'day' : 'action')}>
        <option value="action">{t('device_energy.per_action')}</option>
        <option value="day">{t('device_energy.per_day')}</option>
      </select>
    </div>}
    {load.status === 'loading' && <Skeleton label={t('device_energy.loading')} lines={4} />}
    {load.status === 'unavailable' && <div className="object-page__state"><Alert variant="danger" title={t('device_energy.failed')}>{t('common.try_again_soon')}</Alert><Button variant="secondary" onClick={onRetry}>{t('common.try_again')}</Button></div>}
    {load.status === 'ready' && rows.length === 0 && <EmptyState title={t('device_energy.empty_title')} description={t('device_energy.empty')} />}
    {load.status === 'ready' && rows.length > 0 && <>
      <p className="device-battery__hint" role="status">{t(load.next ? 'device_energy.count_so_far' : 'device_energy.count', {rows: rows.length, devices: devices.length})}</p>
      {view === 'action' ? <ActionTable rows={rows} devices={devices} /> : <DayTable rows={rows} devices={devices} />}
      {load.moreFailed && <Alert variant="danger" title={t('device_energy.more_failed')}>{t('common.try_again_soon')}</Alert>}
      {load.next && <Button variant="secondary" loading={load.loadingMore} onClick={onMore}>{t('device_energy.more')}</Button>}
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
  const t = useT();
  const [load, setLoad] = useState<DeviceEnergyLoad>(canRead ? {status: 'loading'} : {status: 'denied'});
  const [period, setPeriod] = useState<Period>(30);
  const [view, setView] = useState<View>('action');
  const [attempt, setAttempt] = useState(0);
  // The current query's: aborted when the period changes, a retry starts or the page goes, which stops any page of
  // more days asked for under it, so its rows and cursor never land in another query's results.
  const query = useRef<AbortController>(undefined);

  useEffect(() => { document.title = t('shell.document_title', {page: t('settings.device_energy.title')}); }, [t]);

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
