// @vitest-environment happy-dom
// Where the calendar's week starts (ADR 0042 §7): the shown language where its
// catalogue says, else the device's region, in the grids, the navigation and
// the range asked of the engine.
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider, loadMessages} from '../i18n';
import {LANGUAGE_CHOICE_KEY} from '../i18n/storage';
import {createCalendarFixtureClient} from './calendarFixture';
import {addDays, calendarFieldsOf, dayKey} from './calendarRange';
import {RecordCalendar} from './RecordCalendar';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const noop = () => undefined;
// A Sunday, so each start of the week gives another week.
const sunday = new Date(2026, 11, 13);
const starts = {monday: {week: 7, month: '2026-11-30'}, sunday: {week: 13, month: '2026-11-29'}, saturday: {week: 12, month: '2026-11-28'}} as const;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  window.localStorage.clear();
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  window.localStorage.clear();
  vi.restoreAllMocks();
});
const settle = () => act(async () => { for (let i = 0; i < 6; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });

async function open(language: string, preferred: string[], phone = false) {
  vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: phone, media: query, onchange: null, addEventListener: noop, removeEventListener: noop, addListener: noop, removeListener: noop, dispatchEvent: () => false}) as MediaQueryList);
  window.localStorage.setItem(LANGUAGE_CHOICE_KEY, language);
  const messages = await loadMessages(language);
  const client = createCalendarFixtureClient({today: sunday});
  const query = vi.spyOn(client, 'query');
  const object = await client.describe('custom:visit');
  await act(async () => root.render(<LanguageProvider initial={{language, messages}} preferred={preferred}><RecordCalendar client={client} object={object} fields={calendarFieldsOf(object)} today={sunday} onOpen={noop} onNew={noop} /></LanguageProvider>));
  await settle();
  return {asked: () => String(query.mock.calls.at(-1)?.[0])};
}

/** Local midnight of a day of December 2026, as the query writes it. */
const instant = (date: number) => new Date(2026, 11, date).toISOString();

describe.each([
  ['en with the region US', 'en', ['en-US'], 'sunday'],
  ['en with the region GB', 'en', ['en-GB'], 'monday'],
  ['en with the region PT', 'en', ['en-PT'], 'monday'],
  ['en with Portugal known from a later language', 'en', ['en', 'pt-PT'], 'monday'],
  ['en with no region known, as before', 'en', ['en'], 'sunday'],
  ['en with the region EG', 'en', ['en-EG'], 'saturday'],
  ['en after Arabic for Kuwait', 'en', ['ar-KW'], 'saturday'],
  ['pt with no region known', 'pt', ['pt'], 'monday'],
  ['pt-PT', 'pt-PT', ['pt-PT'], 'monday'],
  ['pt-PT with the region US', 'pt-PT', ['en-US'], 'monday'],
] as const)('the week for %s', (_, language, preferred, day) => {
  const {week, month} = starts[day];
  const keys = Array.from({length: 7}, (_, index) => dayKey(addDays(new Date(2026, 11, week), index)));

  it(`starts on ${day} in the month, and under Home and End`, async () => {
    const {asked} = await open(language, [...preferred]);
    expect(container.querySelector('tbody td')?.getAttribute('data-day')).toBe(month);
    expect(asked()).toContain(new Date(`${month}T00:00:00`).toISOString());
    const press = async (key: string) => {
      await act(async () => { document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', {key, bubbles: true, cancelable: true})); });
      return document.activeElement?.closest('[data-day]')?.getAttribute('data-day');
    };
    act(() => container.querySelector<HTMLElement>('[data-day="2026-12-13"] [tabindex="0"], [data-day="2026-12-13"][tabindex="0"]')?.focus());
    expect(await press('Home')).toBe(keys[0]);
    expect(await press('End')).toBe(keys[6]);
  });

  it(`starts on ${day} in the week, the range asked for, and the weeks either side`, async () => {
    const {asked} = await open(language, [...preferred]);
    const toolbar = () => [...container.querySelectorAll<HTMLButtonElement>('button')];
    await act(async () => { toolbar().find(item => ['Week', 'Semana'].includes(item.textContent ?? ''))?.click(); });
    await settle();
    const expectWeek = (first: number) => {
      const title = new RegExp(`\\b0?${new Date(2026, 11, first).getDate()}\\b.*\\b0?${new Date(2026, 11, first + 6).getDate()}\\b`);
      expect(container.querySelector('.record-calendar__title')?.textContent).toMatch(title);
      expect(asked()).toContain(instant(first));
      expect(asked()).toContain(instant(first + 7));
    };
    expectWeek(week);
    const steps = () => [...container.querySelectorAll<HTMLButtonElement>('.record-calendar__step')];
    await act(async () => steps()[1]?.click());
    await settle();
    expectWeek(week + 7);
    await act(async () => steps()[0]?.click());
    await settle();
    expectWeek(week);
  });

  it(`starts on ${day} in the agenda's days on a phone`, async () => {
    const {asked} = await open(language, [...preferred], true);
    const strip = [...container.querySelectorAll('.record-calendar__strip-day')].map(item => /\d+/.exec(item.textContent ?? '')?.[0]);
    expect(strip).toEqual(keys.map(key => String(Number(key.slice(-2)))));
    expect(asked()).toContain(instant(week));
  });
});
