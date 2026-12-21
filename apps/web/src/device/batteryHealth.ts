import type {EnergyReports} from './energy';

/*
 * Starting values, to calibrate against phones: the battery model is not
 * yet calibrated (docs/operations/battery.md), so these thresholds are a
 * first guess at what "little" and "a lot" of battery mean for the app.
 */

/** How far back the gauge looks. */
export const BATTERY_WINDOW_DAYS = 7;
/** Processor seconds per hour on screen from which use counts as moderate. */
export const MODERATE_CPU_SECONDS_PER_HOUR = 60;
/** Processor seconds per hour on screen from which use counts as high. */
export const HIGH_CPU_SECONDS_PER_HOUR = 180;

const DAY_MS = 24 * 3600 * 1000;

/**
 * How much battery the app has used lately, from the device's reports:
 * `unavailable` where the device keeps none, `none` before the first one
 * in the window arrives (iOS sends them about once a day).
 */
export type BatteryHealth = 'unavailable' | 'none' | 'low' | 'moderate' | 'high';

/**
 * Rates the last `BATTERY_WINDOW_DAYS` days of reports. High when iOS
 * itself flagged the app (a processor or disk-write exception) or the app
 * averaged `HIGH_CPU_SECONDS_PER_HOUR` or more of processor time per hour
 * on screen; moderate on any hang or from `MODERATE_CPU_SECONDS_PER_HOUR`;
 * low otherwise. Days with no time on screen add nothing to the average.
 */
export function batteryHealth(reports: EnergyReports, now: number): BatteryHealth {
  if (!reports.available) return 'unavailable';
  const since = now - BATTERY_WINDOW_DAYS * DAY_MS;
  const recent = reports.reports.filter(report => {
    const at = Date.parse(report.end || report.begin);
    return Number.isFinite(at) && at >= since;
  });
  if (recent.length === 0) return 'none';
  let cpu = 0;
  let foreground = 0;
  let flagged = false;
  let hung = false;
  for (const report of recent) {
    if (report.kind === 'diagnostics') {
      if (report.cpuExceptions > 0 || report.diskWriteExceptions > 0) flagged = true;
      if (report.hangs > 0) hung = true;
    } else if (report.foregroundSeconds > 0) {
      cpu += report.cpuSeconds;
      foreground += report.foregroundSeconds;
    }
  }
  const perHour = foreground > 0 ? cpu / foreground * 3600 : 0;
  if (flagged || perHour >= HIGH_CPU_SECONDS_PER_HOUR) return 'high';
  if (hung || perHour >= MODERATE_CPU_SECONDS_PER_HOUR) return 'moderate';
  return 'low';
}
