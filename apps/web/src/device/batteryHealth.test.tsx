import {renderToStaticMarkup} from 'react-dom/server';
import {describe, expect, it} from 'vitest';
import {BatteryMeter} from './BatteryGauge';
import {batteryHealth, HIGH_CPU_SECONDS_PER_HOUR, MODERATE_CPU_SECONDS_PER_HOUR} from './batteryHealth';
import type {DiagnosticsReport, EnergyReports, MetricsReport} from './energy';

const now = Date.parse('2026-12-08T12:00:00Z');

function metrics(cpuSeconds: number, foregroundSeconds: number, end = '2026-12-07T00:00:00Z'): MetricsReport {
  return {kind: 'metrics', begin: '2026-12-06T00:00:00Z', end, appVersion: '1.0', cpuSeconds, foregroundSeconds, backgroundSeconds: 0, writtenBytes: 0, wifiBytes: 0, cellularBytes: 0, actions: []};
}

function diagnostics(counts: Partial<Pick<DiagnosticsReport, 'cpuExceptions' | 'diskWriteExceptions' | 'hangs' | 'crashes'>>, end = '2026-12-07T00:00:00Z'): DiagnosticsReport {
  return {kind: 'diagnostics', begin: '2026-12-06T00:00:00Z', end, cpuExceptions: 0, diskWriteExceptions: 0, hangs: 0, crashes: 0, ...counts};
}

const kept = (...reports: EnergyReports['reports']): EnergyReports => ({available: true, keepDays: 30, reports});
/** Processor seconds for an hour on screen at the given rate. */
const perHour = (seconds: number) => metrics(seconds, 3600);

describe('battery health', () => {
  it('says when the device keeps no reports, and when none have come yet', () => {
    expect(batteryHealth({available: false, keepDays: 0, reports: []}, now)).toBe('unavailable');
    expect(batteryHealth(kept(), now)).toBe('none');
    // Only the last seven days count.
    expect(batteryHealth(kept(perHour(500), diagnostics({cpuExceptions: 1}), metrics(1, 3600, '2026-11-30T00:00:00Z')), Date.parse('2026-12-20T00:00:00Z'))).toBe('none');
  });

  it('rates processor time per hour on screen at each boundary', () => {
    expect(MODERATE_CPU_SECONDS_PER_HOUR).toBe(60);
    expect(HIGH_CPU_SECONDS_PER_HOUR).toBe(180);
    expect(batteryHealth(kept(perHour(59.9)), now)).toBe('low');
    expect(batteryHealth(kept(perHour(60)), now)).toBe('moderate');
    expect(batteryHealth(kept(perHour(179.9)), now)).toBe('moderate');
    expect(batteryHealth(kept(perHour(180)), now)).toBe('high');
    // Averaged over the days: 30 s in one hour and 150 s in another is 90 s an hour.
    expect(batteryHealth(kept(perHour(30), perHour(150)), now)).toBe('moderate');
    // A day with no time on screen adds nothing.
    expect(batteryHealth(kept(perHour(10), metrics(5000, 0)), now)).toBe('low');
  });

  it('rates what iOS flagged above the processor time', () => {
    expect(batteryHealth(kept(perHour(1), diagnostics({hangs: 1})), now)).toBe('moderate');
    expect(batteryHealth(kept(perHour(1), diagnostics({cpuExceptions: 1})), now)).toBe('high');
    expect(batteryHealth(kept(perHour(1), diagnostics({diskWriteExceptions: 2})), now)).toBe('high');
    expect(batteryHealth(kept(perHour(1), diagnostics({crashes: 3})), now)).toBe('low');
  });
});

describe('the battery gauge', () => {
  it('shows each rating as a meter whose word is always written out', () => {
    for (const [health, value, word] of [['low', '0', 'Low'], ['moderate', '1', 'Moderate'], ['high', '2', 'High']] as const) {
      const html = renderToStaticMarkup(<BatteryMeter health={health} />);
      expect(html).toContain('role="meter"');
      expect(html).toContain('aria-label="Battery use"');
      expect(html).toContain('aria-valuemin="0"');
      expect(html).toContain('aria-valuemax="2"');
      expect(html).toContain(`aria-valuenow="${value}"`);
      expect(html).toContain(`aria-valuetext="${word}"`);
      expect(html).toContain(`Battery use: ${word} — `);
      expect(html.match(/data-current="true"/g)).toHaveLength(1);
    }
    expect(renderToStaticMarkup(<BatteryMeter health="low" />)).toContain('in the last 7 days');
  });

  it('shows only a line before the first report, or where the device keeps none', () => {
    const none = renderToStaticMarkup(<BatteryMeter health="none" />);
    expect(none).not.toContain('role="meter"');
    expect(none).toContain('Battery use: no reports yet.');
    const unavailable = renderToStaticMarkup(<BatteryMeter health="unavailable" />);
    expect(unavailable).not.toContain('role="meter"');
    expect(unavailable).toContain('Battery use: not available on this device.');
  });
});
