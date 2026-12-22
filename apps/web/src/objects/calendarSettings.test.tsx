// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectField} from './api';
import {CalendarSettings} from './ObjectManager';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const access = {read: true, create: true, edit: true, delete: true, view_all: false, modify_all: false};
const field = (apiName: string, label: string, type: ObjectField['type'], indexed = true): ObjectField => ({apiName, label, description: null, type, origin: 'workspace', required: false, unique: false, indexed, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1});
const booking: ObjectDescription = {
  apiName: 'custom:booking', label: 'Booking', pluralLabel: 'Bookings', description: null, origin: 'workspace', keyPrefix: '002', nameLabel: 'Booking name', inNavigation: true,
  sharingModel: 'read_write', grantHierarchy: true, trackHistory: false, notesEnabled: true, pathField: null, version: 4, access,
  fields: [field('custom:starts', 'Starts', 'date_time'), field('custom:ends', 'Ends', 'date_time', false), field('custom:due', 'Due', 'date'), field('custom:followup', 'Follow-up', 'date', false), field('custom:note', 'Note', 'text')],
};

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

const select = (label: string) => [...container.querySelectorAll('label')].find(item => item.textContent?.startsWith(label))?.control as HTMLSelectElement;
const options = (label: string) => [...select(label).options].map(option => option.text);
const choose = (label: string, value: string) => act(() => {
  const element = select(label);
  element.value = value;
  element.dispatchEvent(new Event('change', {bubbles: true}));
});
// Values in messages are wrapped in bidi isolation marks.
const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
const savedWith = (onSaved: ReturnType<typeof vi.fn>) => plain(String(onSaved.mock.calls[0]?.[0]));
const button = (name: string) => [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name);

describe('the Object Manager start and end setting', () => {
  it('offers date fields for the start, and for the end only others of its type', async () => {
    const updateObject = vi.fn(async () => booking);
    const onSaved = vi.fn();
    act(() => root.render(<CalendarSettings client={{updateObject}} object={booking} onSaved={onSaved} />));
    expect(options('Starts on')).toEqual(['None', 'Starts', 'Ends', 'Due', 'Follow-up']);
    expect(select('Ends on').disabled).toBe(true);
    expect(button('Save start and end')?.disabled).toBe(true);
    choose('Starts on', 'custom:starts');
    expect(options('Ends on')).toEqual(['None', 'Ends']);
    choose('Ends on', 'custom:ends');
    await act(async () => { button('Save start and end')?.click(); });
    expect(updateObject).toHaveBeenCalledWith('custom:booking', 4, {calendar_start: 'custom:starts', calendar_end: 'custom:ends'});
    expect(savedWith(onSaved)).toBe('Bookings now run from Starts to Ends.');
  });

  it('clears an end that no longer fits a new start, and None clears both', async () => {
    const updateObject = vi.fn(async () => booking);
    const onSaved = vi.fn();
    act(() => root.render(<CalendarSettings client={{updateObject}} object={{...booking, calendarStart: 'custom:starts', calendarEnd: 'custom:ends'}} onSaved={onSaved} />));
    expect(select('Ends on').value).toBe('custom:ends');
    choose('Starts on', 'custom:due');
    expect(select('Ends on').value).toBe('');
    expect(options('Ends on')).toEqual(['None', 'Follow-up']);
    choose('Starts on', '');
    await act(async () => { button('Save start and end')?.click(); });
    expect(updateObject).toHaveBeenCalledWith('custom:booking', 4, {calendar_start: null, calendar_end: null});
    expect(savedWith(onSaved)).toBe('Bookings no longer say when they start and end.');
  });

  it('says when the start is not indexed, since the calendar offers indexed fields only', () => {
    act(() => root.render(<CalendarSettings client={{updateObject: vi.fn()}} object={booking} onSaved={vi.fn()} />));
    choose('Starts on', 'custom:followup');
    expect(plain(container.textContent)).toContain('The calendar offers indexed fields only. Index Follow-up in its field settings');
    choose('Starts on', 'custom:due');
    expect(container.textContent).not.toContain('The calendar offers indexed fields only.');
  });

  it('shows the server\'s refusal', async () => {
    const updateObject = vi.fn(async () => { throw new ObjectsApiError('invalid', 'validation.failed', [{field: 'calendar_end', code: 'objects.calendar_field_invalid', detail: 'the calendar end must be another of the object\'s active fields of the start\'s type'}]); });
    act(() => root.render(<CalendarSettings client={{updateObject}} object={booking} onSaved={vi.fn()} />));
    choose('Starts on', 'custom:due');
    await act(async () => { button('Save start and end')?.click(); });
    expect(container.querySelector('.ui-alert')?.textContent).toContain('Some values need attention.');
    expect(container.querySelector('.ui-alert li')?.textContent).toContain('calendar_end');
  });

  it('shows a plugin object\'s choice without changing it', () => {
    act(() => root.render(<CalendarSettings client={{updateObject: vi.fn()}} object={{...booking, origin: 'plugin', calendarStart: 'custom:starts', calendarEnd: 'custom:ends'}} onSaved={vi.fn()} />));
    expect(select('Starts on').disabled).toBe(true);
    expect(select('Ends on').disabled).toBe(true);
    expect(select('Ends on').value).toBe('custom:ends');
    expect(button('Save start and end')).toBeUndefined();
  });

  it('is checked by the fixture client as the server checks it', async () => {
    const client = createFixtureObjectsClient();
    const {objects} = await client.listObjects();
    const described = await client.describe(objects[0]?.apiName ?? '');
    const text = described.fields.find(item => item.type === 'text');
    await expect(client.updateObject(described.apiName, described.version, {calendar_start: text?.apiName ?? 'x'})).rejects.toBeInstanceOf(ObjectsApiError);
  });
});
