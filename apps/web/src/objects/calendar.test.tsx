// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {ObjectsApiError, type ObjectsClient, type QueryResult} from './api';
import {calendarFixtureObject, createCalendarFixtureClient, DUE_ON, ENDS_AT, STARTS_AT, VISIT} from './calendarFixture';
import {calendarFieldsOf, CALENDAR_MAX_ENTRIES, CALENDAR_PAGE} from './calendarRange';
import {ObjectHome} from './ObjectPages';
import {sourceText} from '../i18n';
import {moveProblem, RecordCalendar} from './RecordCalendar';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

// Wednesday 9 December 2026.
const today = new Date(2026, 11, 9);
let container: HTMLDivElement;
let root: Root;
let phone = false;

beforeEach(() => {
  phone = false;
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  window.localStorage.clear();
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: phone && query.includes('48rem'), media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as MediaQueryList);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

const settle = () => act(async () => { for (let i = 0; i < 4; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
const button = (name: string) => [...container.querySelectorAll('button')].find(item => item.textContent?.trim() === name || item.getAttribute('aria-label') === name);
const click = async (element: Element | undefined | null) => { await act(async () => { (element as HTMLElement).click(); }); await settle(); };
const names = () => [...container.querySelectorAll('.record-calendar__name')].map(item => item.textContent);
const cell = (key: string) => container.querySelector(`[data-cell="${key}"]`) as HTMLElement;
const title = () => container.querySelector('.record-calendar__title')?.textContent?.replace(/[\u2068\u2069]/g, '');

async function calendar(client: ObjectsClient, options: {locale?: string; onOpen?: (id: string) => void; onNew?: (presets: Record<string, {value: string; label: string}>) => void; field?: string; dir?: 'rtl'; scope?: {workspaceId: string; memberId?: string}} = {}) {
  const object = await client.describe(VISIT);
  if (options.field) window.localStorage.setItem(`limiara.objects.calendar.${VISIT}`, JSON.stringify({field: options.field, view: 'month'}));
  if (options.dir) container.setAttribute('dir', options.dir);
  await act(async () => { root.render(<RecordCalendar client={client} object={object} fields={calendarFieldsOf(object)} today={today} locale={options.locale ?? 'en-GB'} onOpen={options.onOpen ?? vi.fn()} onNew={options.onNew ?? vi.fn()} preferenceScope={options.scope} />); });
  await settle();
  return object;
}

async function drag(entryName: string, target: string) {
  await dragElement([...container.querySelectorAll('.record-calendar__entry')].find(item => item.querySelector('.record-calendar__name')?.textContent === entryName) as HTMLElement, target);
}

async function dragElement(entry: HTMLElement, target: string) {
  const data = {effectAllowed: '', dropEffect: '', setData: vi.fn(), getData: vi.fn()};
  const fire = (element: HTMLElement, type: string) => {
    const event = new Event(type, {bubbles: true, cancelable: true});
    Object.defineProperty(event, 'dataTransfer', {value: data});
    element.dispatchEvent(event);
  };
  await act(async () => { fire(entry, 'dragstart'); });
  await act(async () => { fire(cell(target), 'dragover'); });
  await act(async () => { fire(cell(target), 'drop'); });
  await settle();
}

describe('entries that end (ADR 0041 §4)', () => {
  // An entry's first day's piece; the days it carries on into come before it in a week's hour rows.
  const entryNamed = (name: string) => [...container.querySelectorAll<HTMLElement>('.record-calendar__entry')].find(item => !item.dataset.continues && item.querySelector('.record-calendar__name')?.textContent === name) as HTMLElement;

  it('asks for the end with the start, and draws each visit down to its end', async () => {
    const client = createCalendarFixtureClient({today, ends: true});
    const query = vi.spyOn(client, 'query');
    await calendar(client);
    expect(query).toHaveBeenCalledWith(expect.stringContaining(`${ENDS_AT} AS calendar_end_value, ${STARTS_AT} AS calendar_value`), expect.anything(), expect.anything());
    expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:30');
    await click(button('Week'));
    expect(container.querySelector('table[data-spans]')).not.toBeNull();
    expect(entryNamed('Boiler service, Rue Lepic').dataset.span).toBe('2');
    expect(entryNamed('Heat pump install, Delacroix').dataset.span).toBe('3');
    expect(entryNamed('Heat pump install, Delacroix').style.getPropertyValue('--calendar-span')).toBe('3');
    // A visit past midnight runs to the bottom of its first day and says when it ends.
    expect(entryNamed('Quarterly check, Bastille').dataset.span).toBe('6');
    expect(entryNamed('Quarterly check, Bastille').textContent).toContain('18:00 – 10 Dec 1:00');
  });

  it('draws an entry on every day it covers, from midnight on the days it carries on into', async () => {
    const client = createCalendarFixtureClient({today, ends: true});
    const query = vi.spyOn(client, 'query');
    await calendar(client);
    await click(button('Week'));
    // Entries still going when the range starts are asked for too.
    expect(query).toHaveBeenLastCalledWith(expect.stringMatching(new RegExp(`WHERE \\(${STARTS_AT} >= \\S+ OR ${ENDS_AT} > \\S+\\) AND`)), expect.anything(), expect.anything());
    const pieces = [...container.querySelectorAll('.record-calendar__entry')].filter(item => item.querySelector('.record-calendar__name')?.textContent === 'Quarterly check, Bastille') as HTMLElement[];
    expect(pieces).toHaveLength(2);
    const [next, first] = pieces as [HTMLElement, HTMLElement];
    expect(first.dataset.continues).toBeUndefined();
    expect(first.closest('td')?.dataset.hour).toBe('18');
    expect(next.dataset.continues).toBe('true');
    expect(next.closest('td')?.dataset.day).toBe('2026-12-10');
    expect(next.closest('td')?.dataset.hour).toBe('0');
    expect(next.style.getPropertyValue('--calendar-length')).toBe('1');
    expect(next.textContent).toContain('to 1:00');
  });

  it('moves an entry by whole days when a day it carries on into is dragged', async () => {
    const client = createCalendarFixtureClient({today, ends: true});
    const update = vi.spyOn(client, 'updateRecord');
    await calendar(client);
    await click(button('Week'));
    const next = [...container.querySelectorAll<HTMLElement>('td[data-day="2026-12-10"] .record-calendar__entry[data-continues]')][0];
    expect(next).toBeDefined();
    await dragElement(next as HTMLElement, '2026-12-11|5');
    expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 10, 18).toISOString(), [ENDS_AT]: new Date(2026, 11, 11, 1).toISOString()});
  });

  it('moves the end with the start in the same update, keeping the length', async () => {
    const client = createCalendarFixtureClient({today, ends: true});
    const update = vi.spyOn(client, 'updateRecord');
    await calendar(client);
    await drag('Heat pump install, Delacroix', '2026-12-15');
    expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 15, 14).toISOString(), [ENDS_AT]: new Date(2026, 11, 15, 16, 30).toISOString()});
    expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:30');
    expect(container.querySelector('[aria-live="polite"].sr-only')?.textContent).toBe('Heat pump install, Delacroix moved to Tuesday 15 December at 14:00 to 16:30.');

    await click(button('Move Annual inspection, Moulin school to…'));
    expect(document.querySelector('.ui-modal')?.textContent).toContain('Ends at moves with it, so the length stays the same.');
    const input = document.querySelector('.ui-modal input') as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    await act(async () => { setter?.call(input, '2026-12-11T10:30'); input.dispatchEvent(new Event('input', {bubbles: true})); });
    await act(async () => { (document.querySelector('.ui-modal form') as HTMLFormElement).requestSubmit(); });
    await settle();
    expect(update).toHaveBeenLastCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 11, 10, 30).toISOString(), [ENDS_AT]: new Date(2026, 11, 11, 11, 30).toISOString()});
  });

  it('starts a new visit from a slot with an hour to its end', async () => {
    const onNew = vi.fn();
    await calendar(createCalendarFixtureClient({today, ends: true}), {onNew});
    await click(button('New visit on Friday 18 December'));
    const [from, to] = [new Date(2026, 11, 18, 9).toISOString(), new Date(2026, 11, 18, 10).toISOString()];
    expect(onNew).toHaveBeenCalledWith({[STARTS_AT]: {value: from, label: from}, [ENDS_AT]: {value: to, label: to}});
  });

  describe('resizing an entry', () => {
    const handle = () => button('Change when Heat pump install, Delacroix ends') as HTMLButtonElement;
    const key = async (target: HTMLElement, name: string) => { await act(async () => { target.dispatchEvent(new KeyboardEvent('keydown', {key: name, bubbles: true, cancelable: true})); }); await settle(); };
    const pointer = async (target: HTMLElement, type: string, clientY: number) => {
      await act(async () => {
        const event = new MouseEvent(type, {bubbles: true, cancelable: true, button: 0, clientY});
        Object.defineProperty(event, 'pointerId', {value: 1});
        target.dispatchEvent(event);
      });
      await settle();
    };

    it('changes only the end from the keyboard, a quarter hour at a time', async () => {
      const client = createCalendarFixtureClient({today, ends: true});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Week'));
      expect(handle().title).toBe('Drag, or press the up and down arrow keys and then Enter, to change when it ends.');
      await key(handle(), 'ArrowDown');
      await key(handle(), 'ArrowDown');
      // Drawn at once, saved only on Enter.
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 17:00');
      expect(update).not.toHaveBeenCalled();
      await key(handle(), 'Enter');
      expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[ENDS_AT]: new Date(2026, 11, 9, 17).toISOString()});
      expect(container.querySelector('[aria-live="polite"].sr-only')?.textContent).toBe('Heat pump install, Delacroix now runs Wednesday 9 December at 14:00 to 17:00.');
    });

    it('leaves the end as it was on Escape', async () => {
      const client = createCalendarFixtureClient({today, ends: true});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Week'));
      await key(handle(), 'ArrowUp');
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:15');
      await key(handle(), 'Escape');
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:30');
      expect(update).not.toHaveBeenCalled();
    });

    it('follows a drag of the bottom edge down the hour rows', async () => {
      const client = createCalendarFixtureClient({today, ends: true});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Week'));
      // The start cell is the 14:00 row, 48 pixels tall, at the top of the page.
      const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({top: 0, height: 48, bottom: 48, left: 0, right: 100, width: 100, x: 0, y: 0, toJSON: () => ({})});
      await pointer(handle(), 'pointerdown', 120);
      await pointer(handle(), 'pointermove', 170);
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 17:30');
      await pointer(handle(), 'pointerup', 170);
      rect.mockRestore();
      expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[ENDS_AT]: new Date(2026, 11, 9, 17, 30).toISOString()});
    });

    it('follows the hour under the pointer when the grid scrolls during the drag', async () => {
      const client = createCalendarFixtureClient({today, ends: true});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Week'));
      const at = (top: number) => ({top, height: 48, bottom: top + 48, left: 0, right: 100, width: 100, x: 0, y: top, toJSON: () => ({})});
      const rect = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(at(0));
      await pointer(handle(), 'pointerdown', 120);
      // The wheel scrolls the grid up by two rows; the pointer stays where it was.
      rect.mockReturnValue(at(-96));
      await pointer(handle(), 'pointermove', 120);
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 18:30');
      await pointer(handle(), 'pointerup', 125);
      rect.mockRestore();
      expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[ENDS_AT]: new Date(2026, 11, 9, 18, 30).toISOString()});
    });

    it('says why when the end cannot change, and puts it back', async () => {
      const client = createCalendarFixtureClient({today, ends: true, rejectUpdates: 'Visits end by six.'});
      await calendar(client);
      await click(button('Week'));
      await key(handle(), 'ArrowDown');
      await key(handle(), 'Enter');
      expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:30');
      expect(container.querySelector('.ui-alert')?.textContent).toContain('Visits end by six.');
    });

    it('sits on the last day of an entry over several days, and keeps the end on that day', async () => {
      const client = createCalendarFixtureClient({today, ends: true});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Week'));
      const handles = [...container.querySelectorAll<HTMLButtonElement>('.record-calendar__resize')].filter(item => item.getAttribute('aria-label') === 'Change when Quarterly check, Bastille ends');
      expect(handles).toHaveLength(1);
      const last = handles[0] as HTMLButtonElement;
      expect(last.closest('td')?.dataset.day).toBe('2026-12-10');
      // Up eight quarters from 1:00 would leave the day; it stops a quarter hour in.
      for (let step = 0; step < 8; step += 1) await key(last, 'ArrowUp');
      await key(last, 'Enter');
      expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[ENDS_AT]: new Date(2026, 11, 10, 0, 15).toISOString()});
    });

    it('is not offered without an end the member may change, nor in the month', async () => {
      await calendar(createCalendarFixtureClient({today, ends: true}));
      expect(container.querySelector('.record-calendar__resize')).toBeNull();
      await click(button('Week'));
      expect(container.querySelector('.record-calendar__resize')).not.toBeNull();
      act(() => root.unmount());
      root = createRoot(container);
      await calendar(createCalendarFixtureClient({today, ends: 'readOnly'}));
      await click(button('Week'));
      expect(container.querySelector('.record-calendar__resize')).toBeNull();
    });
  });

  it('keeps entries in place when the member may read the end but not change it', async () => {
    await calendar(createCalendarFixtureClient({today, ends: 'readOnly'}));
    expect(entryNamed('Heat pump install, Delacroix').textContent).toContain('14:00 – 16:30');
    expect(container.querySelector('.record-calendar__entry[draggable="true"]')).toBeNull();
    expect(container.querySelector('.record-calendar__move')).toBeNull();
  });

  it('shows and moves starts alone when the member cannot read the end', async () => {
    const client = createCalendarFixtureClient({today, ends: 'hidden'});
    const query = vi.spyOn(client, 'query');
    const update = vi.spyOn(client, 'updateRecord');
    await calendar(client);
    expect(query.mock.calls.every(([q]) => !q.includes(ENDS_AT))).toBe(true);
    expect(entryNamed('Heat pump install, Delacroix').textContent).not.toContain('16:30');
    await drag('Heat pump install, Delacroix', '2026-12-15');
    expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 15, 14).toISOString()});
  });
});

describe('the calendar view (#357)', () => {
  it('shows a month in the locale: en-GB starts on Monday with a 24-hour clock', async () => {
    const client = createCalendarFixtureClient({today});
    const query = vi.spyOn(client, 'query');
    await calendar(client);
    expect(title()).toBe('December 2026');
    expect([...container.querySelectorAll('thead th abbr')].map(item => item.getAttribute('title'))).toEqual(['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday']);
    expect(container.querySelector('table[role="grid"]')?.getAttribute('aria-labelledby')).toBe(container.querySelector('.record-calendar__title')?.id);
    // Only the shown weeks are fetched, a page at a time.
    expect(query).toHaveBeenCalledWith(expect.stringContaining(`${STARTS_AT} >= ${new Date(2026, 10, 30).toISOString()} AND ${STARTS_AT} < ${new Date(2027, 0, 4).toISOString()}`), expect.objectContaining({pageSize: CALENDAR_PAGE}), expect.anything());
    const day = cell('2026-12-09');
    expect(day.getAttribute('aria-current')).toBe('date');
    expect(day.tabIndex).toBe(0);
    expect(day.textContent).toContain('9:30');
    expect(day.textContent).not.toContain('AM');
    expect(day.textContent).toContain('14:00');
    // Four entries that day: two shown, and the rest offered in the day view.
    expect(day.querySelectorAll('.record-calendar__entry')).toHaveLength(2);
    expect(button('Show all 4 entries on Wednesday 9 December')?.textContent).toBe('2 more');
  });

  it('uses the en-US week and 12-hour clock', async () => {
    await calendar(createCalendarFixtureClient({today}), {locale: 'en-US'});
    expect([...container.querySelectorAll('thead th abbr')].map(item => item.textContent)[0]).toBe('Sun');
    expect(cell('2026-11-29')).toBeTruthy();
    expect(cell('2026-12-09').textContent).toContain('9:30 AM');
    expect(cell('2026-12-09').textContent).toContain('2:00 PM');
  });

  it('shows a week and a day as hours, and a date field as one all-day row', async () => {
    await calendar(createCalendarFixtureClient({today}));
    await click(button('Week'));
    expect(title()).toMatch(/^7\s?–\s?13 Dec 2026$/);
    expect(container.querySelectorAll('thead th[role="columnheader"]')).toHaveLength(7);
    expect(cell('2026-12-09|9').textContent).toContain('Boiler service, Rue Lepic');
    expect(cell('2026-12-09|14').textContent).toContain('Heat pump install');
    expect(container.querySelector('th[scope="row"]')?.textContent).toBe('0:00');
    await click(button('Day'));
    expect(title()).toBe('Wednesday, 9 December 2026');
    expect(container.querySelectorAll('thead th[role="columnheader"]')).toHaveLength(1);
    await click(button('Next day'));
    expect(title()).toBe('Thursday, 10 December 2026');
    expect(names()).toEqual(['Annual inspection, Moulin school']);
    await click(button('Today'));
    expect(title()).toBe('Wednesday, 9 December 2026');
    // The field picker: the report due date has no time.
    const select = container.querySelector('select') as HTMLSelectElement;
    await act(async () => { select.value = DUE_ON; select.dispatchEvent(new Event('change', {bubbles: true})); });
    await settle();
    await click(button('Week'));
    expect(container.querySelector('th[scope="row"]')?.textContent).toBe('All day');
    expect(cell('2026-12-09').textContent).toContain('Warranty check, Les Halles');
  });

  it('moves the focus with the arrow keys and across months', async () => {
    await calendar(createCalendarFixtureClient({today}));
    const key = async (name: string) => { await act(async () => { (document.activeElement as HTMLElement).dispatchEvent(new KeyboardEvent('keydown', {key: name, bubbles: true})); }); await settle(); };
    act(() => cell('2026-12-09').focus());
    await key('ArrowRight');
    expect(document.activeElement).toBe(cell('2026-12-10'));
    await key('ArrowDown');
    expect(document.activeElement).toBe(cell('2026-12-17'));
    await key('Home');
    expect(document.activeElement).toBe(cell('2026-12-14'));
    await key('PageDown');
    expect(title()).toBe('January 2027');
    expect(document.activeElement).toBe(cell('2027-01-14'));
  });

  it('opens an entry, and starts a new record from a slot with its date', async () => {
    const onOpen = vi.fn();
    const onNew = vi.fn();
    await calendar(createCalendarFixtureClient({today}), {onOpen, onNew});
    await click(container.querySelector('.record-calendar__open'));
    expect(onOpen).toHaveBeenCalledWith(expect.stringMatching(/^vis/));
    await click(button('New visit on Friday 18 December'));
    expect(onNew).toHaveBeenCalledWith({[STARTS_AT]: {value: new Date(2026, 11, 18, 9).toISOString(), label: new Date(2026, 11, 18, 9).toISOString()}});
    await act(async () => { cell('2026-12-21').dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', bubbles: true})); });
    expect(onNew).toHaveBeenLastCalledWith({[STARTS_AT]: expect.objectContaining({value: new Date(2026, 11, 21, 9).toISOString()})});
  });

  it('saves a drag with the record version, keeping the time', async () => {
    const client = createCalendarFixtureClient({today});
    const update = vi.spyOn(client, 'updateRecord');
    await calendar(client);
    await drag('Annual inspection, Moulin school', '2026-12-15');
    expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 15, 8).toISOString()});
    expect(cell('2026-12-15').textContent).toContain('Annual inspection, Moulin school');
    expect(cell('2026-12-10').textContent).not.toContain('Annual inspection');
    expect(container.querySelector('[aria-live="polite"].sr-only')?.textContent).toBe('Annual inspection, Moulin school moved to Tuesday 15 December at 8:00.');
  });

  it('puts the entry back and shows the API error when a move is refused', async () => {
    const client = createCalendarFixtureClient({today, rejectUpdates: 'Visits cannot be booked at weekends.'});
    await calendar(client);
    await drag('Annual inspection, Moulin school', '2026-12-12');
    expect(cell('2026-12-10').textContent).toContain('Annual inspection, Moulin school');
    expect(cell('2026-12-12').textContent).not.toContain('Annual inspection');
    expect(container.querySelector('.ui-alert')?.textContent).toContain('Visits cannot be booked at weekends.');
  });

  it('moves through the Move dialog, and keeps it open on a refusal', async () => {
    const client = createCalendarFixtureClient({today, rejectUpdates: 'The site is closed that day.'});
    await calendar(client);
    await click(button('Move Annual inspection, Moulin school to…'));
    const input = document.querySelector('.ui-modal input') as HTMLInputElement;
    expect(input.type).toBe('datetime-local');
    expect(input.value).toBe('2026-12-10T08:00');
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    await act(async () => { setter?.call(input, '2026-12-11T10:30'); input.dispatchEvent(new Event('input', {bubbles: true})); });
    await act(async () => { (document.querySelector('.ui-modal form') as HTMLFormElement).requestSubmit(); });
    await settle();
    expect(document.querySelector('.ui-modal')?.textContent).toContain('The site is closed that day.');
    expect(cell('2026-12-10').textContent).toContain('Annual inspection');

    const ok = createCalendarFixtureClient({today});
    const update = vi.spyOn(ok, 'updateRecord');
    act(() => root.unmount());
    root = createRoot(container);
    await calendar(ok);
    await click(button('Move Annual inspection, Moulin school to…'));
    const next = document.querySelector('.ui-modal input') as HTMLInputElement;
    await act(async () => { setter?.call(next, '2026-12-11T10:30'); next.dispatchEvent(new Event('input', {bubbles: true})); });
    await act(async () => { (document.querySelector('.ui-modal form') as HTMLFormElement).requestSubmit(); });
    await settle();
    expect(update).toHaveBeenCalledWith(VISIT, expect.any(String), 1, {[STARTS_AT]: new Date(2026, 11, 11, 10, 30).toISOString()});
    expect(document.querySelector('.ui-modal')).toBeNull();
    expect(cell('2026-12-11').textContent).toContain('Annual inspection');
  });

  it('offers no drag or move when the field is read-only for the member (G5)', async () => {
    await calendar(createCalendarFixtureClient({today, readOnly: true}));
    expect(container.querySelector('.record-calendar__entry[draggable="true"]')).toBeNull();
    expect(container.querySelector('.record-calendar__move')).toBeNull();
    expect(container.querySelector('.record-calendar__new')).toBeNull();
    expect(container.textContent).toContain('Starts at is read-only for you, so entries cannot be moved.');
  });

  it('shows the agenda on a phone, grouped by day under a day strip, from today', async () => {
    phone = true;
    await calendar(createCalendarFixtureClient({today}));
    expect(container.querySelector('table')).toBeNull();
    expect(button('Month')).toBeUndefined();
    const strip = [...container.querySelectorAll('.record-calendar__strip-day')];
    expect(strip).toHaveLength(7);
    expect(strip.find(item => item.getAttribute('aria-pressed') === 'true')?.getAttribute('aria-label')).toBe('Wednesday 9 December, 4 entries');
    expect([...container.querySelectorAll('.record-calendar__agenda-day h3')].map(item => item.textContent)).toEqual(['Monday 7 December', 'Wednesday 9 DecemberToday', 'Thursday 10 December', 'Friday 11 December', 'Saturday 12 December']);
    expect(button('New visit on this day')).toBeTruthy();
    await click(strip[6]);
    expect(container.querySelector('[data-selected] h3')?.textContent).toBe('Sunday 13 December');
    expect(container.textContent).toContain('Nothing on this day.');
    await click(button('Next week'));
    expect(title()).toMatch(/^14\s?–\s?20 Dec 2026$/);
  });

  it('says when nothing is scheduled, and when loading fails or is refused', async () => {
    await calendar(createCalendarFixtureClient({today, empty: true}));
    expect(container.querySelector('.record-calendar__empty')?.textContent).toBe('No visits this month.Choose + on a day to add one.');
    expect(container.querySelector('table[role="grid"]')).toBeTruthy();

    act(() => root.unmount());
    root = createRoot(container);
    phone = true;
    await calendar(createCalendarFixtureClient({today, empty: true}));
    expect(container.querySelector('.ui-empty-state h3')?.textContent).toBe('No visits this week.');

    act(() => root.unmount());
    root = createRoot(container);
    phone = false;
    await calendar(createCalendarFixtureClient({today, queryFails: 'unavailable'}));
    expect(container.textContent).toContain('The calendar could not be loaded');
    expect(button('Try again')).toBeTruthy();

    act(() => root.unmount());
    root = createRoot(container);
    await calendar(createCalendarFixtureClient({today, queryFails: 'denied'}));
    expect(container.textContent).toContain('Permission needed');
  });

  it('renders right to left in Hebrew: the locale week, and arrows that follow the page', async () => {
    await calendar(createCalendarFixtureClient({today}), {locale: 'he', dir: 'rtl'});
    // Hebrew weeks start on Sunday.
    expect(cell('2026-11-29')).toBeTruthy();
    expect(container.querySelector('thead th abbr')?.getAttribute('title')).toBe(new Intl.DateTimeFormat('he', {weekday: 'long'}).format(new Date(2026, 10, 29)));
    expect(title()).toBe(new Intl.DateTimeFormat('he', {month: 'long', year: 'numeric'}).format(today));
    act(() => cell('2026-12-09').focus());
    await act(async () => { cell('2026-12-09').dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowLeft', bubbles: true})); });
    await settle();
    expect(document.activeElement).toBe(cell('2026-12-10'));
  });

  it('folds search and filters into one row on a phone, so the agenda starts near the top', async () => {
    phone = true;
    window.localStorage.setItem(`limiara.objects.view.${VISIT}`, 'calendar');
    await act(async () => { root.render(<ObjectHome client={createCalendarFixtureClient({today})} apiName={VISIT} onNavigate={vi.fn()} />); });
    await settle();
    const form = container.querySelector('form[role="search"]') as HTMLFormElement;
    const toggle = button('Search and filters') as HTMLButtonElement;
    expect(form.hidden).toBe(true);
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(toggle.getAttribute('aria-controls')).toBe(form.id);
    expect(container.querySelector('.object-toolbar--compact [aria-label="View"]')).toBeTruthy();
    expect(container.querySelector('.record-calendar__strip')).toBeTruthy();
    await click(toggle);
    expect(form.hidden).toBe(false);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(toggle.textContent).toBe('Hide search and filters');
  });

  it('is offered on an object home with an indexed date field, beside Table', async () => {
    const client = createCalendarFixtureClient({today});
    await act(async () => { root.render(<ObjectHome client={client} apiName={VISIT} onNavigate={vi.fn()} />); });
    await settle();
    await click(button('Calendar'));
    expect(container.querySelector('.record-calendar')).toBeTruthy();
    expect(window.localStorage.getItem(`limiara.objects.view.${VISIT}`)).toBe('calendar');
    await click(container.querySelector('.record-calendar__new'));
    expect(document.querySelector('.ui-modal')?.textContent).toContain('New visit');
    expect((document.querySelector('.ui-modal input[type="datetime-local"]') as HTMLInputElement).value).toMatch(/T09:00$/);
    const noDates = {...calendarFixtureObject(), fields: calendarFixtureObject().fields.filter(item => item.type === 'text')};
    expect(calendarFieldsOf(noDates)).toEqual([]);
  });

  describe('security review fixes', () => {
    it('stops paging at the entry cap even when rows are left out', async () => {
      const client = createCalendarFixtureClient({today});
      let calls = 0;
      client.query = async (): Promise<QueryResult> => {
        calls += 1;
        if (calls > 50) throw new Error('runaway paging');
        return {object: VISIT, columns: [], rows: Array.from({length: CALENDAR_PAGE}, () => ({name: 'No id'})), nextCursor: String(calls)};
      };
      await calendar(client);
      expect(calls).toBe(Math.ceil(CALENDAR_MAX_ENTRIES / CALENDAR_PAGE));
      expect(container.textContent).not.toContain('could not be loaded');
      expect(container.textContent).toContain(`Only the first ${CALENDAR_MAX_ENTRIES} visits are shown.`);
    });

    it('sends nothing when an entry is dropped or moved to where it already is', async () => {
      const client = createCalendarFixtureClient({today});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await drag('Annual inspection, Moulin school', '2026-12-10');
      await click(button('Move Annual inspection, Moulin school to…'));
      await act(async () => { (document.querySelector('.ui-modal form') as HTMLFormElement).requestSubmit(); });
      await settle();
      expect(update).not.toHaveBeenCalled();
      expect(document.querySelector('.ui-modal')).toBeNull();
    });

    it('remembers choices per workspace and member', async () => {
      const client = createCalendarFixtureClient({today});
      await calendar(client, {scope: {workspaceId: 'ws-a', memberId: 'm-1'}});
      await click(button('Week'));
      expect(window.localStorage.getItem(`limiara.objects.calendar.ws-a.m-1.${VISIT}`)).toContain('"week"');
      expect(window.localStorage.getItem(`limiara.objects.calendar.${VISIT}`)).toBeNull();
      act(() => root.unmount());
      root = createRoot(container);
      await calendar(client, {scope: {workspaceId: 'ws-b', memberId: 'm-1'}});
      expect(title()).toBe('December 2026');

      act(() => root.unmount());
      root = createRoot(container);
      await act(async () => { root.render(<ObjectHome client={client} apiName={VISIT} onNavigate={vi.fn()} preferenceScope={{workspaceId: 'ws-a', memberId: 'm-1'}} />); });
      await settle();
      await click(button('Calendar'));
      expect(window.localStorage.getItem(`limiara.objects.view.ws-a.m-1.${VISIT}`)).toBe('calendar');
      expect(window.localStorage.getItem(`limiara.objects.view.${VISIT}`)).toBeNull();
    });

    it('falls back to the member locale for a locale Intl refuses, and without formatRange', async () => {
      await calendar(createCalendarFixtureClient({today}), {locale: 'not a locale!!'});
      expect(title()).toBe('December 2026');

      act(() => root.unmount());
      root = createRoot(container);
      phone = true;
      const formatRange = Object.getOwnPropertyDescriptor(Intl.DateTimeFormat.prototype, 'formatRange');
      Reflect.deleteProperty(Intl.DateTimeFormat.prototype, 'formatRange');
      try {
        await calendar(createCalendarFixtureClient({today}));
        expect(title()).toBe('7 Dec 2026 – 13 Dec 2026');
      } finally {
        if (formatRange) Object.defineProperty(Intl.DateTimeFormat.prototype, 'formatRange', formatRange);
      }
    });

    it('shows only the generic message for an error that is not the API\'s', () => {
      expect(moveProblem(sourceText, new Error('TypeError: fetch failed at bridge.ts:41'), 'Visit A', calendarFixtureObject(), 'Starts at').replace(/[\u2068\u2069]/g, '')).toBe('Visit A could not be moved.');
    });

    it('names each field a refused move still needs', () => {
      const refused = new ObjectsApiError('invalid', 'validation.failed', [
        {field: 'custom:site', code: 'records.value_required', detail: 'Site is required'},
        {field: STARTS_AT, code: 'rules.failed', detail: 'Visits end by six.'},
      ]);
      for (const kind of ['move', 'resize'] as const) {
        expect(moveProblem(sourceText, refused, 'Visit A', calendarFixtureObject(), 'Starts at', kind).replace(/[\u2068\u2069]/g, '')).toBe(`Site: ${sourceText('issue.records.value_required')} Visits end by six.`);
      }
    });
  });

  describe('PR review fixes', () => {
    const deferred = <T,>() => {
      let resolve: (value: T) => void = () => undefined;
      let reject: (reason: unknown) => void = () => undefined;
      const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
      return {promise, resolve, reject};
    };

    it('sends nothing when Move is submitted unchanged for a time with seconds', async () => {
      const client = createCalendarFixtureClient({today});
      const [annual] = (await client.query(`SELECT name, version, ${STARTS_AT} AS calendar_value FROM ${VISIT} WHERE ${STARTS_AT} >= ${new Date(2026, 11, 10).toISOString()} AND ${STARTS_AT} < ${new Date(2026, 11, 11).toISOString()} ORDER BY ${STARTS_AT} ASC`)).rows;
      await client.updateRecord(VISIT, String(annual?.id), 1, {[STARTS_AT]: new Date(2026, 11, 10, 8, 0, 45, 123).toISOString().replace(/Z$/, '456Z')});
      const update = vi.spyOn(client, 'updateRecord');
      await calendar(client);
      await click(button('Move Annual inspection, Moulin school to…'));
      await act(async () => { (document.querySelector('.ui-modal form') as HTMLFormElement).requestSubmit(); });
      await settle();
      expect(update).not.toHaveBeenCalled();
      expect(document.querySelector('.ui-modal')).toBeNull();
    });

    it('focuses the day keyboard navigation chose once a new range has loaded', async () => {
      const client = createCalendarFixtureClient({today});
      const query = client.query.bind(client);
      const january = deferred<void>();
      client.query = async (q, options, signal) => {
        if (q.includes(new Date(2026, 11, 28).toISOString())) await january.promise;
        return query(q, options, signal);
      };
      await calendar(client);
      act(() => cell('2026-12-14').focus());
      await act(async () => { cell('2026-12-14').dispatchEvent(new KeyboardEvent('keydown', {key: 'PageDown', bubbles: true})); });
      await settle();
      expect(container.querySelector('table[role="grid"]')).toBeNull();
      await act(async () => { january.resolve(); });
      await settle();
      expect(title()).toBe('January 2027');
      expect(document.activeElement).toBe(cell('2027-01-14'));
    });

    it('leaves the new date field\'s entries alone when an earlier move settles', async () => {
      for (const outcome of ['saved', 'refused'] as const) {
        const client = createCalendarFixtureClient({today});
        const update = client.updateRecord.bind(client);
        const patch = deferred<void>();
        client.updateRecord = async (...args) => { await patch.promise; if (outcome === 'refused') throw new Error('refused'); return update(...args); };
        await calendar(client);
        await drag('Annual inspection, Moulin school', '2026-12-15');
        const select = container.querySelector('.record-calendar__options select') as HTMLSelectElement;
        const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')?.set;
        await act(async () => { setter?.call(select, DUE_ON); select.dispatchEvent(new Event('change', {bubbles: true})); });
        await settle();
        expect(cell('2026-12-10').textContent).toContain('Annual inspection, Moulin school');
        await act(async () => { patch.resolve(); });
        await settle();
        expect(cell('2026-12-10').textContent).toContain('Annual inspection, Moulin school');
        expect(cell('2026-12-15').textContent).not.toContain('Annual inspection');
        act(() => root.unmount());
        root = createRoot(container);
        window.localStorage.clear();
      }
    });
  });
});
