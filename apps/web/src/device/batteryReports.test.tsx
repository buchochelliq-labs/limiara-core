// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {BatteryGauge} from './BatteryGauge';
import {BatteryReports, duration, ShareWithWorkspace, sharingRereadMs, size} from './BatteryReports';
import {createEnergyClient, energyExportFromApi, energyReportsFromApi, energySharingFromApi, EnergyError, type EnergyClient, type EnergyReports, type EnergySharing} from './energy';

/** Text without the marks and tags that isolate a name inside a message. */
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]|<\/?bdi>/g, '');

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const kept = {
  available: true,
  keep_days: 30,
  reports: [
    {kind: 'diagnostics', begin: '2026-12-05T00:00:00Z', end: '2026-12-06T00:00:00Z', hangs: 2, crashes: 0},
    {
      kind: 'metrics', begin: '2026-12-05T00:00:00Z', end: '2026-12-06T00:00:00Z', app_version: '0.4.0',
      cpu_seconds: 42.5, foreground_seconds: 600, background_seconds: 30, written_bytes: 2_500_000,
      wifi_up_bytes: 1000, wifi_down_bytes: 9000, cellular_up_bytes: 0, cellular_down_bytes: 0,
      actions: [
        {name: 'search', count: 4, cpu_seconds: 0.4, written_bytes: 0, average_seconds: 0.05},
        {name: 'sync_push', count: 12, cpu_seconds: 3.2, written_bytes: 4096, average_seconds: 0.2},
      ],
    },
    {kind: 'metrics', begin: '2026-12-04T00:00:00Z', end: '2026-12-05T00:00:00Z', cpu_seconds: 1, actions: []},
  ],
};

const off: EnergySharing = {available: true, on: false, deletionPending: false, sentDays: 0, lastSentAt: null, problem: null};

function client(overrides: Partial<EnergyClient> = {}): EnergyClient {
  return {
    reports: vi.fn(async () => energyReportsFromApi(kept)),
    exportReports: vi.fn(async () => ({outcome: 'shared' as const, detail: null, reports: 3})),
    sharing: vi.fn(async () => off),
    setSharing: vi.fn(async (on: boolean) => on ? {...off, on: true, sentDays: 2, lastSentAt: '2026-12-07T08:00:00Z'} : {...off, deletionPending: true}),
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

async function render(element: React.ReactElement) {
  await act(async () => { root.render(element); });
  await act(async () => { await Promise.resolve(); });
}

function button(name: string): HTMLButtonElement {
  const found = [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name);
  if (!found) throw new Error(`no button ${name}: ${container.innerHTML}`);
  return found;
}

describe('battery reports from the shell', () => {
  it('reads each kind it knows, newest first, and drops what it does not', () => {
    const reports = energyReportsFromApi({
      ...kept,
      reports: [...kept.reports, {kind: 'thermal', begin: '2026-12-06T00:00:00Z'}, {kind: 'metrics'}, 'junk'],
    });
    expect(reports.available).toBe(true);
    expect(reports.keepDays).toBe(30);
    expect(reports.reports.map(report => `${report.kind} ${report.begin.slice(0, 10)}`)).toEqual([
      'diagnostics 2026-12-05', 'metrics 2026-12-05', 'metrics 2026-12-04',
    ]);
    const day = reports.reports[1];
    expect(day.kind === 'metrics' && day.wifiBytes).toBe(10_000);
    expect(day.kind === 'metrics' && day.actions.map(action => action.name)).toEqual(['search', 'sync_push']);
  });

  it('never shows a number the shell got wrong', () => {
    const reports = energyReportsFromApi({available: true, reports: [{
      kind: 'metrics', begin: '2026-12-05T00:00:00Z', cpu_seconds: -5, written_bytes: 'lots', foreground_seconds: Number.NaN,
      actions: [{name: 'search', count: Infinity}, {count: 3}],
    }]});
    const day = reports.reports[0];
    expect(day.kind === 'metrics' && [day.cpuSeconds, day.writtenBytes, day.foregroundSeconds]).toEqual([0, 0, 0]);
    expect(day.kind === 'metrics' && day.actions).toEqual([{name: 'search', count: 0, cpuSeconds: 0, writtenBytes: 0, averageSeconds: 0}]);
    expect(energyReportsFromApi(null)).toEqual({available: false, keepDays: 0, reports: []});
  });

  it('reads what the export sheet did', () => {
    expect(energyExportFromApi({outcome: 'shared', detail: null, reports: 3})).toEqual({outcome: 'shared', detail: null, reports: 3});
    expect(energyExportFromApi({outcome: 'exploded'}).outcome).toBe('unavailable');
  });

  it('asks the shell for the reports and posts the export', async () => {
    const fetcher = vi.fn(async (path: string | URL | Request, _init?: RequestInit) => new Response(JSON.stringify(
      String(path).endsWith('/export') ? {outcome: 'cancelled', reports: 2} : kept,
    ), {status: 200}));
    const energy = createEnergyClient(fetcher as typeof fetch);
    expect((await energy.reports()).reports).toHaveLength(3);
    expect((await energy.exportReports()).outcome).toBe('cancelled');
    expect(fetcher.mock.calls.map(([path, init]) => `${init?.method ?? 'GET'} ${String(path)}`)).toEqual([
      'GET /api/device/energy', 'POST /api/device/energy/export',
    ]);
    const refused = createEnergyClient((async () => new Response(JSON.stringify({code: 'device.energy_none_yet', detail: 'none'}), {status: 409})) as typeof fetch);
    await expect(refused.exportReports()).rejects.toMatchObject({code: 'device.energy_none_yet'});
  });

  it('formats durations and sizes for reading', () => {
    expect(duration(0.2)).toBe('200 ms');
    expect(duration(42.5)).toBe('42.5 s');
    expect(duration(600)).toBe('10 min');
    expect(duration(7200)).toBe('2 h');
    expect(size(2_500_000)).toMatch(/2\.5\s?MB/);
    expect(size(0)).toMatch(/0\s?byte/);
  });
});

describe('the battery use page', () => {
  it('shows each day’s totals, its actions by processor time, and its diagnostics', async () => {
    await render(<BatteryReports client={client()} onDone={() => undefined} />);
    const days = container.querySelectorAll('.device-battery__day');
    expect(days).toHaveLength(2);
    const newest = days[0];
    expect(newest.textContent).toContain('42.5 s');
    expect(newest.textContent).toContain('10 min');
    expect(plain(newest.textContent)).toContain('Diagnostics: 2 hangs.');
    expect(plain(newest.textContent)).toContain('App version 0.4.0');
    const rows = [...newest.querySelectorAll('tbody th')].map(cell => cell.textContent);
    expect(rows).toEqual(['Sync push', 'Search']);
    expect(days[1].textContent).toContain('No marked actions ran that day.');
    expect(container.textContent).toContain('for 30 days');
  });

  it('exports the reports through the sheet and says what happened', async () => {
    const energy = client();
    await render(<BatteryReports client={energy} onDone={() => undefined} />);
    await act(async () => button('Export the reports…').click());
    expect(energy.exportReports).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Exported 3 reports.');

    const cancelled = client({exportReports: vi.fn(async () => ({outcome: 'cancelled' as const, detail: null, reports: 3}))});
    await render(<BatteryReports client={cancelled} onDone={() => undefined} />);
    await act(async () => button('Export the reports…').click());
    expect(container.querySelector('[role="status"]')?.textContent).toBe('The export was cancelled.');

    const none = client({exportReports: vi.fn(async () => { throw new EnergyError('device.energy_none_yet', 'none'); })});
    await render(<BatteryReports client={none} onDone={() => undefined} />);
    await act(async () => button('Export the reports…').click());
    expect(container.querySelector('[role="alert"]')?.textContent).toContain('nothing to export yet');

    const unavailable = client({exportReports: vi.fn(async () => ({outcome: 'unavailable' as const, detail: 'the export sheet could not be shown', reports: 3}))});
    await render(<BatteryReports client={unavailable} onDone={() => undefined} />);
    await act(async () => button('Export the reports…').click());
    expect(plain(container.querySelector('[role="alert"]')?.textContent)).toBe('The reports were not exported: the export sheet could not be shown.');
  });

  it('shows every report of a day, grouped by the local day, newest first', async () => {
    const noon = (day: number, hour: number) => new Date(2026, 11, day, hour).toISOString();
    const twice = {available: true, keep_days: 30, reports: [
      {kind: 'metrics', begin: noon(5, 1), end: noon(5, 9), cpu_seconds: 1, actions: []},
      {kind: 'metrics', begin: noon(5, 10), end: noon(5, 22), cpu_seconds: 7200, actions: []},
      {kind: 'diagnostics', begin: noon(5, 2), end: noon(5, 3), hangs: 1},
      {kind: 'diagnostics', begin: noon(5, 2), end: noon(5, 3), crashes: 1},
    ]};
    await render(<BatteryReports client={client({reports: vi.fn(async () => energyReportsFromApi(twice))})} onDone={() => undefined} />);
    expect(container.querySelectorAll('.device-battery__day')).toHaveLength(1);
    const periods = [...container.querySelectorAll('.device-battery__day h4')];
    expect(periods).toHaveLength(2);
    const totals = [...container.querySelectorAll('.device-battery__totals dd:first-of-type')].map(item => item.textContent);
    expect(totals[0]).toBe(duration(7200));
    expect(container.querySelectorAll('.device-battery__diagnostics')).toHaveLength(2);
  });

  it('says when there are no reports yet, or none kept here', async () => {
    const empty: EnergyReports = {available: true, keepDays: 30, reports: []};
    await render(<BatteryReports client={client({reports: vi.fn(async () => empty)})} onDone={() => undefined} />);
    expect(container.textContent).toContain('No reports yet');
    expect(container.textContent).not.toContain('Export the reports');

    await render(<BatteryReports client={client({reports: vi.fn(async () => ({...empty, available: false}))})} onDone={() => undefined} />);
    expect(container.textContent).toContain('Battery reports are kept on iPhone');
  });

  it('offers to try again when the reports could not be read', async () => {
    let fail = true;
    const energy = client({reports: vi.fn(async () => {
      if (fail) throw new EnergyError('device.energy_unavailable', 'no');
      return energyReportsFromApi(kept);
    })});
    await render(<BatteryReports client={energy} onDone={() => undefined} />);
    expect(container.textContent).toContain('The battery reports could not be read');
    fail = false;
    await act(async () => button('Try again').click());
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelectorAll('.device-battery__day')).toHaveLength(2);
  });

  it('shows an action name as inert text, never as markup', async () => {
    const reports = energyReportsFromApi({available: true, reports: [{
      kind: 'metrics', begin: '2026-12-05T00:00:00Z',
      actions: [{name: '<img src=x onerror=alert(1)>', count: 1}],
    }]});
    await render(<BatteryReports client={client({reports: vi.fn(async () => reports)})} onDone={() => undefined} />);
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain('<img src=x onerror=alert(1)>');
  });

  it('rates the last days on the sign-in screen, with the full reports behind Details, and is absent without the shell', async () => {
    await render(<BatteryGauge client={client()} now={Date.parse('2026-12-07T12:00:00Z')} />);
    const meter = container.querySelector('[role="meter"]');
    expect(meter?.getAttribute('aria-valuetext')).toBe('High');
    expect(container.textContent).toContain('Battery use: High');
    expect(container.querySelector('.device-battery')).toBeNull();
    await act(async () => button('Details').click());
    await act(async () => { await Promise.resolve(); });
    expect(button('Details').getAttribute('aria-expanded')).toBe('true');
    expect(container.querySelectorAll('.device-battery__day')).toHaveLength(2);
    await act(async () => button('Done').click());
    expect(container.querySelector('.device-battery')).toBeNull();

    await render(<BatteryGauge />);
    expect(container.textContent).toBe('');
  });
});

function toggle(): HTMLInputElement {
  const found = container.querySelector<HTMLInputElement>('input[role="switch"]');
  if (!found) throw new Error(`no switch: ${container.innerHTML}`);
  return found;
}

describe('sharing battery use with the workspace', () => {
  it('reads the shell’s answer and only trusts what it expects', () => {
    expect(energySharingFromApi({available: true, on: true, deletion_pending: false, sent_days: 3, last_sent_at: '2026-12-07T08:00:00Z', problem: null}))
      .toEqual({available: true, on: true, deletionPending: false, sentDays: 3, lastSentAt: '2026-12-07T08:00:00Z', problem: null});
    expect(energySharingFromApi({available: 'yes', on: 1, sent_days: -4, last_sent_at: 'never', problem: ''}))
      .toEqual({available: false, on: false, deletionPending: false, sentDays: 0, lastSentAt: null, problem: null});
  });

  it('reads and changes sharing through the shell', async () => {
    const fetcher = vi.fn(async (_path: string | URL | Request, init?: RequestInit) => new Response(JSON.stringify(
      {available: true, on: init?.method === 'PUT', sent_days: 0},
    ), {status: 200}));
    const energy = createEnergyClient(fetcher as typeof fetch);
    expect((await energy.sharing()).on).toBe(false);
    expect((await energy.setSharing(true)).on).toBe(true);
    expect(fetcher.mock.calls.map(([path, init]) => `${init?.method ?? 'GET'} ${String(path)} ${String(init?.body ?? '')}`)).toEqual([
      'GET /api/device/energy/sharing ', 'PUT /api/device/energy/sharing {"on":true}',
    ]);
    const refused = createEnergyClient((async () => new Response(JSON.stringify({code: 'auth.signed_out', detail: 'no'}), {status: 401})) as typeof fetch);
    await expect(refused.setSharing(true)).rejects.toMatchObject({code: 'auth.signed_out'});
  });

  it('is off until the member turns it on, says what is sent, and what turning it off does', async () => {
    const energy = client();
    await render(<BatteryReports client={energy} canShare onDone={() => undefined} />);
    const sharing = toggle();
    expect(sharing.checked).toBe(false);
    const label = sharing.closest('label');
    expect(label?.textContent?.trim()).toBe('Share with this workspace');
    const hint = document.getElementById(sharing.getAttribute('aria-describedby') ?? '');
    expect(hint?.textContent).toContain('model, iOS version and app version');
    expect(hint?.textContent).toContain('turning it off deletes everything this phone sent');
    expect(container.textContent).toContain('Not shared.');

    await act(async () => sharing.click());
    await act(async () => { await Promise.resolve(); });
    expect(energy.setSharing).toHaveBeenCalledWith(true);
    expect(toggle().checked).toBe(true);
    expect(container.textContent).toContain('the workspace holds 2 days from this phone');

    await act(async () => toggle().click());
    await act(async () => { await Promise.resolve(); });
    expect(energy.setSharing).toHaveBeenLastCalledWith(false);
    expect(toggle().checked).toBe(false);
    expect(container.textContent).toContain('deleted from the workspace as soon as the phone reaches its server');
  });

  it('is disabled while saving, and says why a change was refused', async () => {
    let finish: (value: EnergySharing) => void = () => undefined;
    const slow = client({setSharing: vi.fn(() => new Promise<EnergySharing>(resolve => { finish = resolve; }))});
    await render(<ShareWithWorkspace client={slow} />);
    await act(async () => toggle().click());
    expect(toggle().disabled).toBe(true);
    expect(container.querySelector('[role="status"]')?.textContent).toBe('Saving…');
    await act(async () => finish({...off, on: true}));
    expect(toggle().disabled).toBe(false);

    const refused = client({setSharing: vi.fn(async () => { throw new EnergyError('auth.signed_out', 'no'); })});
    await render(<ShareWithWorkspace client={refused} />);
    await act(async () => toggle().click());
    await act(async () => { await Promise.resolve(); });
    expect(container.querySelector('[role="alert"]')?.textContent).toBe('Sign in to a workspace on this phone to share its battery use.');
    expect(toggle().checked).toBe(false);

    await render(<ShareWithWorkspace client={client()} disabled />);
    expect(toggle().disabled).toBe(true);
  });

  it('is not offered where the shell cannot share, nor off a signed-in workspace', async () => {
    await render(<BatteryReports client={client({sharing: vi.fn(async () => ({...off, available: false}))})} canShare onDone={() => undefined} />);
    expect(container.querySelector('input[role="switch"]')).toBeNull();
    const asked = client();
    await render(<BatteryReports client={asked} onDone={() => undefined} />);
    expect(container.querySelector('input[role="switch"]')).toBeNull();
    expect(asked.sharing).not.toHaveBeenCalled();
  });

  it('shows a loading state, then offers to try again when it could not be read', async () => {
    let fail = true;
    let release: () => void = () => undefined;
    const energy = client({sharing: vi.fn(() => new Promise<EnergySharing>((resolve, reject) => {
      release = () => (fail ? reject(new EnergyError('device.unavailable', 'no')) : resolve(off));
    }))});
    await render(<ShareWithWorkspace client={energy} />);
    expect(container.querySelector('progress')?.getAttribute('aria-label')).toBe('Reading whether this phone shares its battery use');
    await act(async () => release());
    expect(container.textContent).toContain('could not be read');
    fail = false;
    await act(async () => button('Try again').click());
    await act(async () => release());
    expect(toggle().checked).toBe(false);
  });

  it('answers a change at once, then reads again a moment later to show what was sent', async () => {
    vi.useFakeTimers();
    try {
      const sent = {...off, on: true, sentDays: 2, lastSentAt: '2026-12-07T08:00:00Z'};
      const energy = client({
        setSharing: vi.fn(async () => ({...off, on: true})),
        sharing: vi.fn(async () => off),
      });
      await render(<ShareWithWorkspace client={energy} />);
      await act(async () => toggle().click());
      await act(async () => { await Promise.resolve(); });
      expect(toggle().disabled).toBe(false);
      expect(container.querySelector('[role="status"]')?.textContent).toContain('sent in a moment');
      expect(energy.sharing).toHaveBeenCalledTimes(1);

      vi.mocked(energy.sharing).mockImplementation(async () => sent);
      await act(async () => { vi.advanceTimersByTime(sharingRereadMs); });
      await act(async () => { await Promise.resolve(); });
      expect(energy.sharing).toHaveBeenCalledTimes(2);
      expect(container.textContent).toContain('the workspace holds 2 days from this phone');

      // A failed read keeps what is shown.
      vi.mocked(energy.sharing).mockImplementation(async () => { throw new EnergyError('device.unavailable', 'no'); });
      await act(async () => toggle().click());
      await act(async () => { vi.advanceTimersByTime(sharingRereadMs); });
      await act(async () => { await Promise.resolve(); });
      expect(container.querySelector('input[role="switch"]')).not.toBeNull();
      expect(container.textContent).not.toContain('could not be read');
    } finally {
      vi.useRealTimers();
    }
  });

  it('ignores a read started before the latest change', async () => {
    vi.useFakeTimers();
    try {
      let answer: (value: EnergySharing) => void = () => undefined;
      const energy = client({
        setSharing: vi.fn(async (on: boolean) => on ? {...off, on: true} : {...off, deletionPending: true}),
        sharing: vi.fn(async () => off),
      });
      await render(<ShareWithWorkspace client={energy} />);
      await act(async () => toggle().click());
      await act(async () => { await Promise.resolve(); });
      // The read after turning it on is under way...
      vi.mocked(energy.sharing).mockImplementation(() => new Promise<EnergySharing>(resolve => { answer = resolve; }));
      await act(async () => { vi.advanceTimersByTime(sharingRereadMs); });
      expect(energy.sharing).toHaveBeenCalledTimes(2);
      // ...when the member turns it off; its answer comes after.
      await act(async () => toggle().click());
      await act(async () => { await Promise.resolve(); });
      expect(toggle().checked).toBe(false);
      await act(async () => answer({...off, on: true, sentDays: 2, lastSentAt: '2026-12-07T08:00:00Z'}));
      expect(toggle().checked).toBe(false);
      expect(container.textContent).toContain('deleted from the workspace as soon as the phone reaches its server');
    } finally {
      vi.useRealTimers();
    }
  });

  it('says when the last attempt failed and the app will try again', async () => {
    await render(<ShareWithWorkspace client={client({sharing: vi.fn(async () => ({...off, on: true, sentDays: 1, problem: 'device.energy_unreachable'}))})} />);
    expect(container.textContent).toContain('could not be sent; the app tries again after a later sync');
  });
});
