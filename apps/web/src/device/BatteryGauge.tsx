import {useEffect, useId, useState} from 'react';
import {Button} from '../components/ui';
import {useT} from '../i18n';
import type {MessageId} from '../i18n/messages';
import {BatteryReports} from './BatteryReports';
import {BATTERY_WINDOW_DAYS, batteryHealth, type BatteryHealth} from './batteryHealth';
import type {EnergyClient, EnergyReports} from './energy';

const levels = ['low', 'moderate', 'high'] as const;
type Level = typeof levels[number];

const levelNames: Record<Level, MessageId> = {
  low: 'device.battery.level.low',
  moderate: 'device.battery.level.moderate',
  high: 'device.battery.level.high',
};

const summaries: Record<BatteryHealth, MessageId> = {
  low: 'device.battery.summary.low',
  moderate: 'device.battery.summary.moderate',
  high: 'device.battery.summary.high',
  none: 'device.battery.summary.none',
  unavailable: 'device.battery.summary.unavailable',
};

/** The rating as a three-part bar, the current part marked, and its word always shown in the line under it. */
export function BatteryMeter({health}: {health: BatteryHealth}) {
  const t = useT();
  const summaryId = useId();
  const level = levels.find(item => item === health);
  return <div className="battery-gauge__meter">
    {level && <div className="battery-gauge__bar" role="meter" aria-label={t('device.battery.gauge_label')} aria-describedby={summaryId}
      aria-valuemin={0} aria-valuemax={2} aria-valuenow={levels.indexOf(level)} aria-valuetext={t(levelNames[level])}>
      {levels.map(item => <span key={item} aria-hidden="true" data-current={item === level ? 'true' : undefined}
        className={`battery-gauge__segment battery-gauge__segment--${item}`}>{t(levelNames[item])}</span>)}
    </div>}
    <p id={summaryId} className="battery-gauge__summary">{t(summaries[health], {days: BATTERY_WINDOW_DAYS})}</p>
  </div>;
}

/**
 * A high-level view of the app's battery use on this device, for the
 * sign-in screen: how much the last days' reports say the app used, with
 * the full reports behind Details. Absent outside the device shell.
 */
export function BatteryGauge({client, now}: {client?: EnergyClient; now?: number}) {
  const t = useT();
  const detailsId = useId();
  const [reports, setReports] = useState<EnergyReports>();
  const [failed, setFailed] = useState(false);
  const [details, setDetails] = useState(false);
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    client.reports(controller.signal)
      .then(answer => { if (!controller.signal.aborted) setReports(answer); })
      .catch(() => { if (!controller.signal.aborted) setFailed(true); });
    return () => controller.abort();
  }, [client]);
  if (!client) return null;
  if (failed) return <section className="battery-gauge" aria-label={t('device.battery.gauge_label')}><p className="battery-gauge__summary">{t('device.battery.failed')}</p></section>;
  if (!reports) return <section className="battery-gauge" aria-label={t('device.battery.gauge_label')} aria-busy="true"><progress aria-label={t('device.battery.reading')} /></section>;
  const health = batteryHealth(reports, now ?? Date.now());
  return <section className="battery-gauge" aria-label={t('device.battery.gauge_label')}>
    <BatteryMeter health={health} />
    {health !== 'unavailable' && <>
      <Button size="small" variant="quiet" aria-expanded={details} aria-controls={detailsId} onClick={() => setDetails(!details)}>{t('device.battery.details')}</Button>
      <div id={detailsId} hidden={!details}>{details && <BatteryReports client={client} onDone={() => setDetails(false)} />}</div>
    </>}
  </section>;
}
