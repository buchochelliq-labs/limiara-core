// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {activityUnavailable, type ActivityClient, type ActivityOffer, type ActivityState} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {LanguageProvider} from '../i18n/LanguageProvider';
import type {ObjectRecord} from './api';
import {RecordProgress} from './RecordProgress';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// A plugin the page has never heard of: everything it shows comes from the declaration.
const offer: ActivityOffer = {id: 'example.plugin:in_progress', setting: 'Show the task in progress on the lock screen', label: 'Task in progress', enabled: false, object: 'example.plugin:task', whenField: 'example.plugin:status', whenValues: ['in_progress', 'paused'], sinceField: 'example.plugin:started_at'};
// A device that cannot show an activity still says what the workspace declares.
const declared: ActivityState = {...activityUnavailable, activities: [offer]};
const user = {id: 'usr1', displayName: 'Ada'};

function task(values: Record<string, unknown>): ObjectRecord {
  return {id: 'tsk0000000000001', name: 'Fix the door', owner: user, createdAt: '2026-05-04T08:00:00Z', createdBy: user, updatedAt: '2026-05-04T08:00:00Z', updatedBy: user, version: 1, isDeleted: false, archivedAt: null, values, related: {}} as ObjectRecord;
}

function phone(state: ActivityState): ActivityClient {
  return {state: vi.fn(async () => state), change: vi.fn(async () => state), nextOpened: vi.fn(async () => null)};
}

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-05-04T10:00:00Z'));
  localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.useRealTimers();
});

async function show(client: ActivityClient | null, object: string, record: ObjectRecord, preferred = ['en-GB']) {
  await act(async () => root.render(<LanguageProvider preferred={preferred}>
    <ActivityContext.Provider value={client}><RecordProgress object={object} record={record} /></ActivityContext.Provider>
  </LanguageProvider>));
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
}

const started = {'example.plugin:status': 'in_progress', 'example.plugin:started_at': '2026-05-04T09:18:30Z'};

describe('the time in progress on a record’s own page (ADR 0054 §2)', () => {
  it('shows the plugin’s label and counts from the record’s start', async () => {
    const client = phone(declared);
    await show(client, 'example.plugin:task', task(started));
    expect(client.state).toHaveBeenCalledWith('en', expect.anything());
    const timer = container.querySelector('[role="timer"]');
    expect(timer?.querySelector('.record-progress__label')?.textContent).toBe('Task in progress');
    expect(timer?.querySelector('time')?.textContent).toBe('41:30');
    expect(timer?.querySelector('time')?.getAttribute('datetime')).toBe('2026-05-04T09:18:30.000Z');
    // Counted, but not read out every second.
    expect(timer?.getAttribute('aria-live')).toBe('off');
    await act(async () => { vi.advanceTimersByTime(2000); });
    expect(container.querySelector('time')?.textContent).toBe('41:32');
    await act(async () => { vi.advanceTimersByTime(19 * 60_000); });
    expect(container.querySelector('time')?.textContent).toBe('1:00:32');
  });

  it('shows the state before with its own label and start, then moves on with the record', async () => {
    const both: ActivityOffer = {...offer, earlier: {label: 'Task picked up', whenValues: ['picked_up'], sinceField: 'example.plugin:picked_up_at'}};
    const client = phone({...declared, activities: [both]});
    const pickedUp = {'example.plugin:status': 'picked_up', 'example.plugin:picked_up_at': '2026-05-04T09:55:00Z', 'example.plugin:started_at': null};
    await show(client, 'example.plugin:task', task(pickedUp));
    expect(container.querySelector('.record-progress__label')?.textContent).toBe('Task picked up');
    expect(container.querySelector('time')?.textContent).toBe('5:00');
    await show(client, 'example.plugin:task', task({...pickedUp, ...started}));
    expect(container.querySelector('.record-progress__label')?.textContent).toBe('Task in progress');
    expect(container.querySelector('time')?.textContent).toBe('41:30');
    // Without a time for that state, nothing is shown rather than another state's.
    await show(client, 'example.plugin:task', task({...started, 'example.plugin:status': 'picked_up'}));
    expect(container.textContent).toBe('');
  });

  it('asks for the words in the page’s language', async () => {
    const client = phone(declared);
    vi.useRealTimers();
    await show(client, 'example.plugin:task', task(started), ['pt-PT']);
    for (let tries = 0; tries < 100 && !vi.mocked(client.state).mock.calls.some(([language]) => language === 'pt-PT'); tries += 1) {
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 20)); });
    }
    expect(client.state).toHaveBeenCalledWith('pt-PT', expect.anything());
  });

  it('stops when the record is no longer in progress', async () => {
    const client = phone(declared);
    await show(client, 'example.plugin:task', task(started));
    expect(container.querySelector('[role="timer"]')).not.toBeNull();
    await show(client, 'example.plugin:task', task({...started, 'example.plugin:status': 'done'}));
    expect(container.querySelector('[role="timer"]')).toBeNull();
  });

  it('shows nothing for another object, a record not in progress, or a start it cannot read', async () => {
    const client = phone(declared);
    await show(client, 'example.plugin:other', task(started));
    expect(container.textContent).toBe('');
    await show(client, 'example.plugin:task', task({'example.plugin:status': 'scheduled', 'example.plugin:started_at': '2026-05-04T09:18:30Z'}));
    expect(container.textContent).toBe('');
    await show(client, 'example.plugin:task', task({'example.plugin:status': 'in_progress'}));
    expect(container.textContent).toBe('');
    await show(client, 'example.plugin:task', task({'example.plugin:status': 'in_progress', 'example.plugin:started_at': 'soon'}));
    expect(container.textContent).toBe('');
  });

  it('shows nothing in a browser, or where the workspace declares nothing', async () => {
    await show(null, 'example.plugin:task', task(started));
    expect(container.textContent).toBe('');
    await show(phone(activityUnavailable), 'example.plugin:task', task(started));
    expect(container.textContent).toBe('');
  });

  it('counts a start in the future from now', async () => {
    const client = phone(declared);
    const ahead = {...started, 'example.plugin:started_at': '2026-05-04T15:00:00Z'};
    await show(client, 'example.plugin:task', task(ahead));
    expect(container.querySelector('time')?.textContent).toBe('0:00');
    // It keeps counting from the moment it was first shown, as the lock screen does.
    await act(async () => { vi.advanceTimersByTime(65_000); });
    expect(container.querySelector('time')?.textContent).toBe('1:05');
    // The record read again with the same start does not start the count again.
    await show(client, 'example.plugin:task', task(ahead));
    expect(container.querySelector('time')?.textContent).toBe('1:05');
    // A corrected start counts from itself.
    await show(client, 'example.plugin:task', task(started));
    expect(container.querySelector('time')?.textContent).toBe('42:35');
  });
});
