// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import {LanguageProvider} from '../i18n';
import {ObjectsApiError, type ObjectDescription, type ObjectField, type Report} from '../objects/api';
import type {AppCardContribution} from '../shell/types';
import {DashboardCardsError, WorkspaceCardError, type CardBody, type DashboardCardsClient, type WorkspaceCardsClient} from './api';
import {countTrend, formatCardValue, orderCards} from './format';
import {cardLayoutKey, readCardLayout, type CardLayout, type CardLayoutScope} from './layout';
import {DashboardLayoutError, type DashboardLayoutClient} from './layoutStore';
import {arrivalStartedEvent} from '../device/arrival';
import {createDeviceSessionClient} from '../device/session';
import {messageHost} from '../objects/messageLink';
import {LONG_PRESS_MS, TodayCards, type WorkspaceCardsManagement} from './TodayCards';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | undefined;
let container: HTMLDivElement | undefined;

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
  act(() => root?.unmount());
  container?.remove();
  root = undefined;
  container = undefined;
});

const visit = 'platform.fieldservice:visit';
const card = (name: string, presentation: AppCardContribution['presentation'], extra: Partial<AppCardContribution> = {}): AppCardContribution => ({id: `platform.fieldservice:${name}`, plugin: 'platform.fieldservice', label: name, presentation, route: `/o/${visit}`, ...extra});

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: false, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

const visitDescription: ObjectDescription = {
  apiName: visit, label: 'Visit', pluralLabel: 'Visits', description: null, origin: 'plugin', keyPrefix: 'vis', nameLabel: 'Visit', inNavigation: true, sharingModel: 'private', grantHierarchy: true, trackHistory: false, notesEnabled: true, pathField: null, access: {read: true, create: true, edit: true, delete: false, view_all: false, modify_all: false}, version: 1,
  fields: [
    field('platform.fieldservice:status', 'Status', 'picklist', {options: [{value: 'scheduled', label: 'Scheduled', active: true, default: true}, {value: 'in_progress', label: 'In progress', active: true, default: false}]}),
    field('platform.fieldservice:scheduled_start', 'Start', 'date_time'),
  ],
};

const lisbon = {line1: 'Rua Augusta 100', locality: 'Lisboa', postcode: '1100-053', country: 'PT'};
const visitRecord = (id: string, name: string, status = 'scheduled', start = '2026-12-09T09:30:00Z') => ({
  id, name, route: `/o/${visit}/${id}`,
  fields: [{key: 'platform.fieldservice:scheduled_start', label: 'Start', value: start}, {key: 'platform.fieldservice:status', label: 'Status', value: status}],
});

const answers: Record<string, CardBody | DashboardCardsError> = {
  'platform.fieldservice:next_visit': {presentation: 'next', record: {...visitRecord('vis1', 'Boiler service'), address: lisbon}},
  'platform.fieldservice:done_today': {presentation: 'count', count: 2},
  'platform.fieldservice:todays_visits': {presentation: 'list', records: [visitRecord('vis1', 'Boiler service'), visitRecord('vis2', 'Radiator check', 'in_progress')]},
  'platform.fieldservice:unscheduled_jobs': {presentation: 'list', records: [{id: 'job1', name: 'Leaking tap', route: '/o/platform.fieldservice:job/job1', fields: [{key: 'owner', label: 'Owner', value: 'usr-ana'}, {key: 'created_at', label: 'Created', value: '2026-12-01T10:00:00Z'}]}]},
  'platform.fieldservice:pipeline': {presentation: 'report', report: {id: 'rep1', name: 'Pipeline', chart: 'bar', labelColumn: 'stage', valueColumn: 'amount'}, columns: [{key: 'stage', type: 'picklist'}, {key: 'amount', type: 'number'}], rows: [{stage: 'proposal', amount: 12000}, {stage: 'negotiation', amount: 8000}]},
  'platform.fieldservice:rows': {presentation: 'report', report: {id: 'rep2', name: 'Rows', chart: 'table', labelColumn: null, valueColumn: null}, columns: [{key: 'platform.fieldservice:client_name', type: 'text'}], rows: [{'platform.fieldservice:client_name': 'Maria Silva'}]},
};

function client(overrides: Record<string, CardBody | DashboardCardsError> = {}): DashboardCardsClient & {card: ReturnType<typeof vi.fn>} {
  const all = {...answers, ...overrides};
  return {card: vi.fn(async (id: string) => {
    const answer = all[id];
    if (answer === undefined) throw new DashboardCardsError('missing');
    if (answer instanceof DashboardCardsError) throw answer;
    return answer;
  })};
}

const describeVisit = vi.fn(async (apiName: string) => {
  if (apiName === visit) return visitDescription;
  throw new ObjectsApiError('missing');
});
const userName = vi.fn(async (id: string) => (id === 'usr-ana' ? 'Ana Costa' : undefined));

/** A host that keeps no arrangements, as a synced device does: this device's storage holds them. */
const unserved = (): DashboardLayoutClient => ({
  get: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
  put: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
  reset: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
});

async function mount(cards: AppCardContribution[], cardsClient: DashboardCardsClient = client(), onNavigate = vi.fn(), layoutScope?: CardLayoutScope, layouts: DashboardLayoutClient = unserved()) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(<TodayCards cards={cards} client={cardsClient} describe={describeVisit} userName={userName} onNavigate={onNavigate} layoutScope={layoutScope} layouts={layouts} />);
  });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  return {onNavigate};
}

const sections = () => Array.from(container?.querySelectorAll<HTMLElement>('section.today-card') ?? []);
const section = (name: string) => sections().find(element => element.dataset.card === `platform.fieldservice:${name}`);
const headings = () => sections().map(element => element.querySelector('h2')?.textContent);

describe('the hero’s ornament (ADR 0047 §4)', () => {
  it('draws the theme’s ornament on the next card only', async () => {
    await mount([card('next_visit', 'next', {label: 'Next visit'}), card('done_today', 'count')]);
    // Without a chosen theme the shell shows Original, whose ornament is the elephant.
    const next = section('next_visit');
    expect(next?.classList.contains('today-card--ornament')).toBe(true);
    expect(next?.querySelector('svg.hero-ornament--elephant')).not.toBeNull();
    expect(section('done_today')?.querySelector('svg.hero-ornament')).toBeNull();
  });
});

describe('a card on screen that cannot be read again', () => {
  const count = section.bind(null, 'done_today');
  const value = () => count()?.querySelector('.today-count__value')?.textContent;
  async function shown() {
    const refusal: {now: DashboardCardsError | null} = {now: null};
    const cards = {card: vi.fn(async (): Promise<CardBody> => { if (refusal.now) throw refusal.now; return {presentation: 'count', count: 2}; })};
    await mount([card('done_today', 'count')], cards);
    expect(value()).toBe('2');
    vi.useFakeTimers();
    return {refusal, cards};
  }
  afterEach(() => { vi.useRealTimers(); });
  const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
  const again = async () => { await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); }); await pass(1); };
  const returns = async () => { await act(async () => { document.dispatchEvent(new Event('visibilitychange')); }); await pass(1); };

  it('is given up at one deadline, however often something asks for it', async () => {
    const {refusal} = await shown();
    refusal.now = new DashboardCardsError('unavailable');
    for (let index = 0; index < 3; index += 1) { await again(); await pass(4_000); }
    expect(value()).toBe('2');
    for (let index = 0; index < 3; index += 1) { await again(); await pass(4_000); }
    expect(value()).toBeUndefined();
  });

  it('is read again when the app comes back after a lock that outlasted its tries', async () => {
    const {refusal, cards} = await shown();
    refusal.now = new DashboardCardsError('locked');
    await again();
    await pass(60_000);
    expect(value()).toBeUndefined();
    const calls = cards.card.mock.calls.length;
    await pass(60_000);
    expect(cards.card.mock.calls.length).toBe(calls);
    // Still locked: it tries again for as long as before.
    await returns();
    refusal.now = null;
    await pass(1_100);
    expect(value()).toBe('2');
    // One that shows its content is not read again for that.
    const settled = cards.card.mock.calls.length;
    await returns();
    expect(cards.card.mock.calls.length).toBe(settled);
  });
});

describe('Today (ADR 0041 §5)', () => {
  it('puts a next card first, and the others in the app\'s order', async () => {
    expect(orderCards([card('a', 'count'), card('b', 'next'), card('c', 'list'), card('d', 'next')]).map(item => item.label)).toEqual(['b', 'd', 'a', 'c']);
    await mount([card('done_today', 'count'), card('todays_visits', 'list'), card('next_visit', 'next')]);
    expect(headings()).toEqual(['next_visit', 'done_today', 'todays_visits']);
    for (const element of sections()) expect(element.getAttribute('aria-labelledby')).toBe(element.querySelector('h2')?.id);
  });

  it('shows a count as a large number under its label', async () => {
    await mount([card('done_today', 'count', {label: 'Done today', route: null})]);
    expect(section('done_today')?.querySelector('h2')?.textContent).toBe('Done today');
    expect(section('done_today')?.querySelector('h2 a')).toBeNull();
    expect(section('done_today')?.querySelector('.today-count__value')?.textContent).toBe('2');
  });

  it('lists records with their names linked and their fields as the record pages write them', async () => {
    const {onNavigate} = await mount([card('todays_visits', 'list', {label: "Today's visits", route: `/o/${visit}?view=calendar`})]);
    const items = Array.from(section('todays_visits')?.querySelectorAll('.today-list__item') ?? []);
    expect(items.map(item => item.querySelector('.today-record__name a')?.textContent)).toEqual(['Boiler service', 'Radiator check']);
    expect(items[1]?.querySelector('a')?.getAttribute('href')).toBe(`/o/${visit}/vis2`);
    // The picklist shows its option's label; the start is a date and time in the member's locale.
    expect(items[1]?.textContent).toContain('In progress');
    expect(items[0]?.textContent).not.toContain('2026-12-09T09:30');
    expect(items[0]?.textContent).toContain('2026');
    expect(describeVisit).toHaveBeenCalledWith(visit);
    // The heading opens the card's target, in place.
    const heading = section('todays_visits')?.querySelector<HTMLAnchorElement>('h2 a');
    expect(heading?.getAttribute('href')).toBe(`/o/${visit}?view=calendar`);
    await act(async () => { heading?.click(); });
    expect(onNavigate).toHaveBeenCalledWith(`/o/${visit}?view=calendar`);
  });

  it('names members from the users directory, and writes values readably when a describe cannot be read', async () => {
    await mount([card('unscheduled_jobs', 'list')]);
    const text = section('unscheduled_jobs')?.textContent ?? '';
    expect(text).toContain('Ana Costa');
    expect(text).not.toContain('usr-ana');
    expect(text).not.toContain('2026-12-01T10:00:00Z');
    expect(formatCardValue('owner', 'usr-unknown')).toBe('usr-unknown');
    expect(formatCardValue('x:status', 'new')).toBe('new');
    expect(formatCardValue('x:secret', {masked: '••••'})).toBe('••••');
    expect(formatCardValue('x:address', lisbon)).toContain('Rua Augusta 100');
  });

  it('shows the next record with its address, Directions and Open in Maps', async () => {
    await mount([card('next_visit', 'next', {label: 'Next visit'})]);
    const next = section('next_visit');
    expect(next?.querySelector('.today-next__name a')?.textContent).toBe('Boiler service');
    expect(next?.querySelector('address')?.textContent).toContain('Rua Augusta 100');
    const links = Array.from(next?.querySelectorAll<HTMLAnchorElement>('.today-next__actions a') ?? []);
    expect(links.map(link => link.textContent)).toEqual(['Directions', 'Open in Maps']);
    for (const link of links) {
      expect(new URL(link.href).origin).toBe('https://maps.apple.com');
      expect(link.rel).toBe('noopener noreferrer');
      expect(link.target).toBe('_blank');
    }
    expect(new URL(links[0]?.href ?? '').searchParams.get('daddr')).toBe('Rua Augusta 100, Lisboa, 1100-053, PT');
  });

  it('offers no maps actions without a readable address', async () => {
    await mount([card('next_visit', 'next')], client({'platform.fieldservice:next_visit': {presentation: 'next', record: {...visitRecord('vis1', 'Boiler service'), address: {masked: '••••'}}}}));
    expect(section('next_visit')?.querySelector('.today-next__actions')).toBeNull();
    expect(section('next_visit')?.querySelector('address')).toBeNull();
  });

  it('draws a report card as its chart, or its rows as a table', async () => {
    await mount([card('pipeline', 'report', {route: '/reports/rep1'}), card('rows', 'report')]);
    expect(section('pipeline')?.querySelector('h2 a')?.getAttribute('href')).toBe('/reports/rep1');
    expect(section('pipeline')?.querySelector('figure.report-chart figcaption')?.textContent).toContain('proposal 12000');
    const table = section('rows')?.querySelector('table');
    expect(table?.querySelector('caption')?.textContent?.replace(/[\u2068\u2069]/g, '')).toBe('Rows of rows');
    expect(Array.from(table?.querySelectorAll('th') ?? []).map(cell => cell.textContent)).toEqual(['Client name']);
    expect(table?.querySelector('td')?.textContent).toBe('Maria Silva');
  });

  it('leaves out a card that answers 404, and keeps the others', async () => {
    await mount([card('gone', 'count'), card('done_today', 'count')]);
    expect(headings()).toEqual(['done_today']);
    // No empty widget is left where it would have been.
    expect(Array.from(container?.querySelectorAll<HTMLElement>('li.today-widget') ?? []).map(element => element.dataset.widget)).toEqual(['platform.fieldservice:done_today']);
  });

  it('shows a skeleton while a card loads', async () => {
    let finish: (body: CardBody) => void = () => undefined;
    const slow: DashboardCardsClient = {card: () => new Promise(resolve => { finish = resolve; })};
    await mount([card('done_today', 'count', {label: 'Done today'})], slow);
    expect(section('done_today')?.getAttribute('aria-busy')).toBe('true');
    expect(section('done_today')?.querySelector('[role="status"]')?.getAttribute('aria-label')).toBe('Loading Done today');
    await act(async () => { finish({presentation: 'count', count: 5}); });
    expect(section('done_today')?.hasAttribute('aria-busy')).toBe(false);
    expect(section('done_today')?.querySelector('.today-count__value')?.textContent).toBe('5');
  });

  it('shows a failure on the card alone, with Try again', async () => {
    const flaky = client({'platform.fieldservice:done_today': new DashboardCardsError('unavailable')});
    await mount([card('done_today', 'count'), card('todays_visits', 'list')], flaky);
    const failed = section('done_today');
    expect(failed?.textContent).toContain('This card could not be loaded.');
    expect(section('todays_visits')?.querySelector('.today-list')).not.toBeNull();
    flaky.card.mockImplementation(async () => ({presentation: 'count', count: 7}));
    const retry = failed?.querySelector<HTMLButtonElement>('button');
    expect(retry?.textContent).toBe('Try again');
    expect(retry?.getAttribute('aria-describedby')).toBe(failed?.querySelector('[role="status"]')?.id);
    await act(async () => { retry?.click(); });
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    expect(section('done_today')?.querySelector('.today-count__value')?.textContent).toBe('7');
  });

  it('says so when a card has nothing to show', async () => {
    await mount([card('next_visit', 'next'), card('todays_visits', 'list'), card('rows', 'report')], client({
      'platform.fieldservice:next_visit': {presentation: 'next', record: null},
      'platform.fieldservice:todays_visits': {presentation: 'list', records: []},
      'platform.fieldservice:rows': {presentation: 'report', report: {id: 'r', name: 'R', chart: 'bar', labelColumn: 'a', valueColumn: 'b'}, columns: [], rows: []},
    }));
    expect(section('next_visit')?.querySelector('.today-card__empty')?.textContent).toBe('Nothing next for now.');
    expect(section('todays_visits')?.querySelector('.today-card__empty')?.textContent).toBe('Nothing here right now.');
    expect(section('rows')?.querySelector('.today-card__empty')?.textContent).toBe('No rows to show yet.');
  });

  it('renders text from plugins and records as text, never as markup', async () => {
    const markup = '<img src=x onerror="window.pwned=1">';
    await mount([card('todays_visits', 'list', {label: markup, description: `<script>alert(1)</script>`})], client({
      'platform.fieldservice:todays_visits': {presentation: 'list', records: [{id: 'x', name: markup, route: `/o/${visit}/x`, fields: [{key: 'x:note', label: '<b>Label</b>', value: markup}]}]},
    }));
    const element = section('todays_visits');
    expect(element?.querySelector('img')).toBeNull();
    expect(element?.querySelector('script')).toBeNull();
    expect(element?.querySelector('b')).toBeNull();
    expect(element?.querySelector('h2')?.textContent).toBe(markup);
    expect(element?.querySelector('.today-record__name')?.textContent).toBe(markup);
    expect(element?.textContent).toContain('<b>Label</b>');
    expect((window as {pwned?: number}).pwned).toBeUndefined();
  });

  it('shows a count\'s comparison period under the number, and says the change in words', async () => {
    expect(countTrend(5, {label: 'yesterday', count: 2})).toEqual({direction: 'up', difference: 3});
    expect(countTrend(1, {label: 'yesterday', count: 2})).toEqual({direction: 'down', difference: 1});
    expect(countTrend(2, {label: 'yesterday', count: 2})).toEqual({direction: 'same', difference: 0});
    await mount([card('done_today', 'count'), card('up', 'count'), card('down', 'count'), card('same', 'count')], client({
      'platform.fieldservice:up': {presentation: 'count', count: 5, compare: {label: 'yesterday', count: 2}},
      'platform.fieldservice:down': {presentation: 'count', count: 1, compare: {label: 'last week', count: 4}},
      'platform.fieldservice:same': {presentation: 'count', count: 2, compare: {label: 'yesterday', count: 2}},
    }));
    const plain = (text: string | null | undefined) => (text ?? '').replace(/[⁨⁩]/g, '');
    // Without a comparison, only the number.
    expect(section('done_today')?.querySelector('.today-compare')).toBeNull();
    const up = section('up')?.querySelector('.today-compare');
    expect(plain(up?.querySelector('.today-compare__period')?.textContent)).toBe('2 yesterday');
    expect(up?.querySelector('.today-compare__trend')?.textContent).toBe('+3');
    expect(plain(up?.querySelector('.sr-only')?.textContent)).toBe('3 more than yesterday (2)');
    // The drawn parts are hidden from assistive technology; the sentence says it all.
    expect(up?.querySelector('.today-compare__trend')?.getAttribute('aria-hidden')).toBe('true');
    expect(up?.querySelector('.today-compare__period')?.getAttribute('aria-hidden')).toBe('true');
    const down = section('down')?.querySelector('.today-compare');
    expect(down?.querySelector('.today-compare__trend')?.textContent).toBe('−3');
    expect(plain(down?.querySelector('.sr-only')?.textContent)).toBe('3 fewer than last week (4)');
    expect(plain(section('same')?.querySelector('.today-compare .sr-only')?.textContent)).toBe('The same as yesterday (2)');
    // Each direction has its own arrow shape, never colour alone.
    expect(up?.querySelector('svg')?.outerHTML).not.toBe(down?.querySelector('svg')?.outerHTML);
  });

  it('renders a comparison label as text, never as markup', async () => {
    const markup = '<img src=x onerror=alert(1)>';
    await mount([card('up', 'count')], client({'platform.fieldservice:up': {presentation: 'count', count: 1, compare: {label: markup, count: 0}}}));
    expect(section('up')?.querySelector('img')).toBeNull();
    expect(section('up')?.querySelector('.today-compare__period')?.textContent).toContain(markup);
  });
});

describe('arranging Today\'s widgets (ADR 0048 §5, §6)', () => {
  const scope: CardLayoutScope = {workspaceId: 'ws1', memberId: 'usr-ana', appId: 'platform.fieldservice:jobs'};
  const offered = () => [card('done_today', 'count', {label: 'Done today'}), card('todays_visits', 'list', {label: "Today's visits"}), card('next_visit', 'next', {label: 'Next visit'}), card('unscheduled_jobs', 'list', {label: 'Unscheduled jobs'})];
  const plain = (value: string | null | undefined) => (value ?? '').replace(/[\u2068\u2069]/g, '');
  const editButton = () => container?.querySelector<HTMLButtonElement>('.today-toolbar button');
  const bar = () => container?.querySelector<HTMLElement>('.today-editbar');
  const barButton = (label: string) => Array.from(bar()?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(element => element.textContent === label);
  const board = () => container?.querySelector<HTMLElement>('.today-cards');
  const widgets = () => Array.from(board()?.querySelectorAll<HTMLElement>('li[data-widget]') ?? []);
  const widget = (name: string) => widgets().find(element => element.dataset.widget === `platform.fieldservice:${name}`);
  const named = (label: string) => Array.from(document.querySelectorAll<HTMLButtonElement>('button')).find(element => plain(element.getAttribute('aria-label')) === label);
  const status = () => plain(container?.querySelector('p.sr-only[role="status"]')?.textContent);
  const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  const click = async (element: HTMLElement | undefined | null) => { await act(async () => { element?.click(); }); await settle(); };
  const edit = async () => click(editButton());
  const workspace = (kept?: CardLayout): DashboardLayoutClient & {get: ReturnType<typeof vi.fn>; put: ReturnType<typeof vi.fn>; reset: ReturnType<typeof vi.fn>} => ({
    get: vi.fn(async () => kept),
    put: vi.fn(async () => undefined),
    reset: vi.fn(async () => undefined),
  });
  const sizeButton = (name: string, size: string) => Array.from(widget(name)?.querySelectorAll<HTMLButtonElement>('.today-widget__size') ?? []).find(element => element.getAttribute('aria-label') === size);

  it('is offered only with somewhere to keep it', async () => {
    await mount(offered());
    expect(editButton()).toBeNull();
    expect(container?.querySelector('.today-widget__remove')).toBeNull();
  });

  it('starts from Edit widgets: Add widget, Cancel and Done stand in for the top bar, with the hint, and every widget can be removed, chosen and moved', async () => {
    await mount(offered(), client(), vi.fn(), scope, workspace());
    expect(editButton()?.textContent).toBe('Edit widgets');
    // Phone first: counts are small, the rest medium.
    expect(widget('done_today')?.classList.contains('today-widget--small')).toBe(true);
    expect(widget('todays_visits')?.classList.contains('today-widget--medium')).toBe(true);
    await edit();
    expect(editButton()).toBeNull();
    expect(barButton('Add widget')).toBeDefined();
    expect(barButton('Cancel')).toBeDefined();
    expect(barButton('Done')).toBeDefined();
    expect(container?.querySelector('.today-edit-hint')?.textContent).toBe('Drag to move · tap a widget to resize · – to remove');
    expect(board()?.getAttribute('aria-label')).toBe('Your widgets');
    expect(board()?.getAttribute('aria-describedby')).toBe(container?.querySelector('.today-edit-hint')?.id);
    expect(board()?.classList.contains('today-cards--editing')).toBe(true);
    // Focus moves to the bar, and the change is said.
    await act(async () => { await new Promise(resolve => requestAnimationFrame(() => resolve(undefined))); });
    expect(document.activeElement).toBe(barButton('Add widget'));
    expect(status()).toContain('Arranging your widgets.');
    // A widget's content cannot be used while arranging: a tap chooses it instead.
    expect(widget('todays_visits')?.querySelector('.today-widget__card')?.hasAttribute('inert')).toBe(true);
    for (const label of ['Next visit', 'Done today', "Today's visits", 'Unscheduled jobs']) {
      expect(named(`Remove ${label}`)).toBeDefined();
      expect(named(`Arrange ${label}`)?.getAttribute('aria-pressed')).toBe('false');
    }
    // Next is pinned first: no moves, but sizes; the ends cannot move past.
    expect(named('Move Next visit up')).toBeUndefined();
    expect(widget('next_visit')?.textContent).toContain('Always first');
    expect(named('Move Done today up')?.disabled).toBe(true);
    expect(named('Move Unscheduled jobs down')?.disabled).toBe(true);
    // Every control is at least 44 points: checked in the stylesheet, and here by class.
    expect(named('Move Done today down')?.className).toBe('today-widget__move');
    // Choosing a widget shows its controls.
    await click(named("Arrange Today's visits"));
    expect(widget('todays_visits')?.classList.contains('today-widget--selected')).toBe(true);
    expect(named("Arrange Today's visits")?.getAttribute('aria-pressed')).toBe('true');
  });

  it('moves a widget with Move up and Move down, keeps focus on it and says where it went', async () => {
    await mount(offered(), client(), vi.fn(), scope, workspace());
    await edit();
    named("Move Today's visits up")?.focus();
    await click(named("Move Today's visits up"));
    expect(headings()).toEqual(['Next visit', "Today's visits", 'Done today', 'Unscheduled jobs']);
    expect(status()).toBe("Today's visits moved to 1 of 3.");
    // At the top its Up button is disabled, so focus moves to its Down button.
    expect(document.activeElement).toBe(named("Move Today's visits down"));
    await click(named('Move Done today down'));
    expect(headings()).toEqual(['Next visit', "Today's visits", 'Unscheduled jobs', 'Done today']);
  });

  it('keeps the arrangement in the workspace on Done, with sizes, and leaves arranging', async () => {
    const layouts = workspace();
    await mount(offered(), client(), vi.fn(), scope, layouts);
    await edit();
    await click(named("Move Today's visits up"));
    await click(sizeButton('done_today', 'Large'));
    expect(widget('done_today')?.classList.contains('today-widget--large')).toBe(true);
    expect(sizeButton('done_today', 'Large')?.getAttribute('aria-pressed')).toBe('true');
    expect(status()).toBe('Done today is now large.');
    await click(barButton('Done'));
    expect(layouts.put).toHaveBeenCalledTimes(1);
    expect(layouts.put).toHaveBeenCalledWith('platform.fieldservice:jobs', {
      order: ['platform.fieldservice:todays_visits', 'platform.fieldservice:done_today', 'platform.fieldservice:unscheduled_jobs'],
      hidden: [],
      sizes: {'platform.fieldservice:next_visit': 'medium', 'platform.fieldservice:todays_visits': 'medium', 'platform.fieldservice:done_today': 'large', 'platform.fieldservice:unscheduled_jobs': 'medium'},
    });
    expect(bar()).toBeNull();
    expect(editButton()).not.toBeNull();
    expect(status()).toBe('Your widgets are arranged.');
    expect(headings()).toEqual(['Next visit', "Today's visits", 'Done today', 'Unscheduled jobs']);
    expect(widget('done_today')?.classList.contains('today-widget--large')).toBe(true);
    // The device keeps no copy of what the workspace keeps.
    expect(readCardLayout(scope)).toBeUndefined();
  });

  it('discards every change on Cancel, and on Escape', async () => {
    const layouts = workspace();
    await mount(offered(), client(), vi.fn(), scope, layouts);
    await edit();
    await click(named("Move Today's visits up"));
    await click(named('Remove Unscheduled jobs'));
    await click(barButton('Cancel'));
    expect(headings()).toEqual(['Next visit', 'Done today', "Today's visits", 'Unscheduled jobs']);
    expect(status()).toBe('Nothing changed.');
    await edit();
    await click(sizeButton('done_today', 'Medium'));
    await act(async () => { document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    expect(bar()).toBeNull();
    expect(widget('done_today')?.classList.contains('today-widget--small')).toBe(true);
    expect(layouts.put).not.toHaveBeenCalled();
    expect(layouts.reset).not.toHaveBeenCalled();
  });

  it('keeps nothing when Done changes nothing', async () => {
    const layouts = workspace();
    await mount(offered(), client(), vi.fn(), scope, layouts);
    await edit();
    await click(barButton('Done'));
    expect(bar()).toBeNull();
    expect(layouts.put).not.toHaveBeenCalled();
  });

  it('removes a widget, and Add widget brings it back', async () => {
    const layouts = workspace();
    await mount(offered(), client(), vi.fn(), scope, layouts);
    await edit();
    await click(named('Remove Done today'));
    expect(headings()).toEqual(['Next visit', "Today's visits", 'Unscheduled jobs']);
    expect(status()).toBe('Done today removed. Choose Add widget to bring it back.');
    await click(barButton('Add widget'));
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog?.querySelector('h2')?.textContent).toBe('Add widget');
    expect(Array.from(dialog?.querySelectorAll('.today-add__name') ?? []).map(element => element.textContent)).toEqual(['Done today']);
    await click(named('Add Done today'));
    expect(status()).toBe('Done today added.');
    expect(dialog?.textContent).toContain('Every widget is already on your Today.');
    await click(named('Remove Next visit'));
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close'));
    await click(barButton('Done'));
    expect(layouts.put.mock.calls[0]?.[1]?.hidden).toEqual(['platform.fieldservice:next_visit']);
  });

  it('says when every widget is removed', async () => {
    await mount(offered(), client(), vi.fn(), scope, workspace({order: [], hidden: offered().map(item => item.id), sizes: {}}));
    expect(sections()).toHaveLength(0);
    expect(container?.querySelector('.today-cards__all-hidden')?.textContent).toContain('Edit widgets');
  });

  it('resets to the app\'s widgets from Add widget, and Done forgets the arrangement', async () => {
    const layouts = workspace({order: ['platform.fieldservice:unscheduled_jobs'], hidden: ['platform.fieldservice:done_today'], sizes: {'platform.fieldservice:unscheduled_jobs': 'large'}});
    await mount(offered(), client(), vi.fn(), scope, layouts);
    expect(headings()).toEqual(['Next visit', 'Unscheduled jobs', "Today's visits"]);
    expect(widget('unscheduled_jobs')?.classList.contains('today-widget--large')).toBe(true);
    await edit();
    await click(barButton('Add widget'));
    const reset = Array.from(document.querySelectorAll<HTMLButtonElement>('.today-add button')).find(element => element.textContent === "Reset to the app's widgets");
    await click(reset);
    await click(document.querySelector<HTMLButtonElement>('.ui-modal__close'));
    expect(headings()).toEqual(['Next visit', 'Done today', "Today's visits", 'Unscheduled jobs']);
    await click(barButton('Done'));
    expect(layouts.reset).toHaveBeenCalledWith('platform.fieldservice:jobs');
    expect(layouts.put).not.toHaveBeenCalled();
  });

  it('shows the workspace\'s arrangement over an older one kept on this device, and moves that one to the workspace when changed', async () => {
    window.localStorage.setItem(cardLayoutKey(scope), JSON.stringify({order: ['platform.fieldservice:unscheduled_jobs'], hidden: []}));
    const kept = workspace({order: ['platform.fieldservice:todays_visits', 'platform.fieldservice:done_today'], hidden: [], sizes: {}});
    await mount(offered(), client(), vi.fn(), scope, kept);
    expect(headings()).toEqual(['Next visit', "Today's visits", 'Done today', 'Unscheduled jobs']);
    act(() => root?.unmount());
    container?.remove();
    // With nothing in the workspace yet, the device's arrangement still applies.
    const empty = workspace();
    await mount(offered(), client(), vi.fn(), scope, empty);
    expect(headings()).toEqual(['Next visit', 'Unscheduled jobs', 'Done today', "Today's visits"]);
    await edit();
    await click(named('Move Done today up'));
    await click(barButton('Done'));
    expect(empty.put).toHaveBeenCalledTimes(1);
    expect(window.localStorage.getItem(cardLayoutKey(scope))).toBeNull();
  });

  it('keeps the arrangement on this device where the host keeps none', async () => {
    await mount(offered(), client(), vi.fn(), scope);
    await edit();
    await click(named("Move Today's visits up"));
    await click(barButton('Done'));
    expect(readCardLayout(scope)?.order).toEqual(['platform.fieldservice:todays_visits', 'platform.fieldservice:done_today', 'platform.fieldservice:unscheduled_jobs']);
    expect(status()).toBe('Your widgets are arranged on this device.');
  });

  it('stays arranging, and says so, when the arrangement cannot be kept', async () => {
    const layouts = {...workspace(), put: vi.fn(async () => { throw new DashboardLayoutError('unavailable'); })};
    await mount(offered(), client(), vi.fn(), scope, layouts);
    await edit();
    await click(named("Move Today's visits up"));
    await click(barButton('Done'));
    expect(bar()).not.toBeNull();
    expect(container?.querySelector('.today-edit-error[role="alert"]')?.textContent).toContain('could not be kept');
    expect(headings()[1]).toBe("Today's visits");
    expect(readCardLayout(scope)).toBeUndefined();
  });

  it('waits for the workspace\'s arrangement before arranging, and starts from it', async () => {
    const kept: CardLayout = {order: ['platform.fieldservice:unscheduled_jobs', 'platform.fieldservice:todays_visits'], hidden: ['platform.fieldservice:done_today'], sizes: {'platform.fieldservice:unscheduled_jobs': 'large'}};
    let answer: (layout: CardLayout | undefined) => void = () => undefined;
    const layouts = {...workspace(), get: vi.fn(() => new Promise<CardLayout | undefined>(resolve => { answer = resolve; }))};
    await mount(offered(), client(), vi.fn(), scope, layouts);
    // Still reading it: neither Edit widgets nor a long press starts arranging.
    expect(editButton()?.disabled).toBe(true);
    await edit();
    expect(bar()).toBeNull();
    vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
    try {
      const target = widget('todays_visits')?.querySelector('h2') as HTMLElement;
      await act(async () => { target.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true, cancelable: true, pointerId: 1, pointerType: 'touch', clientX: 10, clientY: 10})); });
      await act(async () => { vi.advanceTimersByTime(LONG_PRESS_MS + 50); });
      expect(bar()).toBeNull();
      await act(async () => { window.dispatchEvent(new PointerEvent('pointerup', {bubbles: true, cancelable: true, pointerId: 1, pointerType: 'touch', clientX: 10, clientY: 10})); });
    } finally {
      vi.useRealTimers();
    }
    await act(async () => { answer(kept); });
    await settle();
    expect(editButton()?.disabled).toBe(false);
    expect(headings()).toEqual(['Next visit', 'Unscheduled jobs', "Today's visits"]);
    await edit();
    expect(bar()).not.toBeNull();
    await click(named("Move Today's visits up"));
    await click(barButton('Done'));
    expect(layouts.put).toHaveBeenCalledTimes(1);
    expect(layouts.put).toHaveBeenCalledWith('platform.fieldservice:jobs', {
      order: ['platform.fieldservice:todays_visits', 'platform.fieldservice:unscheduled_jobs', 'platform.fieldservice:done_today'],
      hidden: ['platform.fieldservice:done_today'],
      sizes: {'platform.fieldservice:next_visit': 'medium', 'platform.fieldservice:todays_visits': 'medium', 'platform.fieldservice:unscheduled_jobs': 'large', 'platform.fieldservice:done_today': 'small'},
    });
  });

  it('leaves out a widget whose card answers 404, while arranging too, and keeps its place in the arrangement', async () => {
    const cards = [card('done_today', 'count', {label: 'Done today'}), card('gone', 'count', {label: 'Gone'}), card('todays_visits', 'list', {label: "Today's visits"})];
    const layouts = workspace();
    await mount(cards, client(), vi.fn(), scope, layouts);
    expect(widget('gone')).toBeUndefined();
    expect(widgets().map(element => element.dataset.widget)).toEqual(['platform.fieldservice:done_today', 'platform.fieldservice:todays_visits']);
    await edit();
    expect(widget('gone')).toBeUndefined();
    expect(named('Remove Gone')).toBeUndefined();
    expect(widgets()).toHaveLength(2);
    // Moves count only the widgets shown: Today's visits goes straight above Done today.
    expect(named('Move Done today down')?.disabled).toBe(false);
    expect(named("Move Today's visits down")?.disabled).toBe(true);
    await click(named("Move Today's visits up"));
    expect(status()).toBe("Today's visits moved to 1 of 2.");
    expect(headings()).toEqual(["Today's visits", 'Done today']);
    await click(barButton('Done'));
    // The unavailable card keeps its place and size, for when it can be shown again.
    expect(layouts.put.mock.calls[0]?.[1]).toEqual({
      order: ['platform.fieldservice:todays_visits', 'platform.fieldservice:done_today', 'platform.fieldservice:gone'],
      hidden: [],
      sizes: {'platform.fieldservice:done_today': 'small', 'platform.fieldservice:gone': 'small', 'platform.fieldservice:todays_visits': 'medium'},
    });
  });

  it('never shows a stored card the app no longer offers, and adds new ones at the end', async () => {
    await mount(offered(), client({'platform.fieldservice:gone': {presentation: 'count', count: 9}}), vi.fn(), scope, workspace({order: ['platform.fieldservice:gone', 'platform.fieldservice:unscheduled_jobs', 'platform.fieldservice:done_today'], hidden: ['platform.fieldservice:gone'], sizes: {}}));
    expect(headings()).toEqual(['Next visit', 'Unscheduled jobs', 'Done today', "Today's visits"]);
  });

  describe('by touch', () => {
    const pointer = (type: string, target: EventTarget, init: PointerEventInit) => act(async () => {
      target.dispatchEvent(new PointerEvent(type, {bubbles: true, cancelable: true, pointerId: 1, ...init}));
    });

    it('starts arranging on a long press, and a press that moves is a scroll', async () => {
      await mount(offered(), client(), vi.fn(), scope, workspace());
      vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
      try {
        const target = widget('todays_visits')?.querySelector('h2') as HTMLElement;
        // A press that moves is a scroll: nothing starts.
        await pointer('pointerdown', target, {pointerType: 'touch', clientX: 10, clientY: 10});
        await pointer('pointermove', window, {pointerType: 'touch', clientX: 10, clientY: 40});
        await act(async () => { vi.advanceTimersByTime(LONG_PRESS_MS + 50); });
        expect(bar()).toBeNull();
        await pointer('pointerup', window, {pointerType: 'touch', clientX: 10, clientY: 40});
        // Held still, it starts arranging with that widget chosen.
        await pointer('pointerdown', target, {pointerType: 'touch', clientX: 10, clientY: 10});
        await act(async () => { vi.advanceTimersByTime(LONG_PRESS_MS - 100); });
        expect(bar()).toBeNull();
        await act(async () => { vi.advanceTimersByTime(150); });
        expect(bar()).not.toBeNull();
        expect(widget('todays_visits')?.classList.contains('today-widget--selected')).toBe(true);
        await pointer('pointerup', window, {pointerType: 'touch', clientX: 10, clientY: 10});
      } finally {
        vi.useRealTimers();
      }
    });

    it('lifts a widget over a Drop here slot and drops it where the pointer leaves it', async () => {
      const layouts = workspace();
      await mount(offered(), client(), vi.fn(), scope, layouts);
      await edit();
      const handle = named('Arrange Done today') as HTMLButtonElement;
      await pointer('pointerdown', handle, {pointerType: 'mouse', button: 0, clientX: 5, clientY: 5});
      await pointer('pointermove', window, {pointerType: 'mouse', clientX: 400, clientY: 900});
      const lifted = widget('done_today');
      expect(lifted?.classList.contains('today-widget--lifted')).toBe(true);
      expect(lifted?.style.left).not.toBe('');
      const drop = board()?.querySelector('.today-widget--drop');
      expect(drop?.textContent).toBe('Drop here');
      expect(drop?.getAttribute('aria-hidden')).toBe('true');
      await pointer('pointerup', window, {pointerType: 'mouse', clientX: 400, clientY: 900});
      expect(board()?.querySelector('.today-widget--drop')).toBeNull();
      expect(headings()).toEqual(['Next visit', "Today's visits", 'Unscheduled jobs', 'Done today']);
      expect(status()).toBe('Done today moved to 3 of 3.');
      // Lifting it chose it; the click that ends the drop does not undo that.
      await click(handle);
      expect(widget('done_today')?.classList.contains('today-widget--selected')).toBe(true);
      await click(barButton('Done'));
      expect(layouts.put.mock.calls[0]?.[1]?.order).toEqual(['platform.fieldservice:todays_visits', 'platform.fieldservice:unscheduled_jobs', 'platform.fieldservice:done_today']);
    });

    it('puts a widget back when the pointer is lost or Escape is pressed mid-drag', async () => {
      await mount(offered(), client(), vi.fn(), scope, workspace());
      await edit();
      const handle = named('Arrange Done today') as HTMLButtonElement;
      await pointer('pointerdown', handle, {pointerType: 'mouse', button: 0, clientX: 5, clientY: 5});
      await pointer('pointermove', window, {pointerType: 'mouse', clientX: 400, clientY: 900});
      await pointer('pointercancel', window, {pointerType: 'mouse'});
      expect(board()?.querySelector('.today-widget--drop')).toBeNull();
      expect(headings()).toEqual(['Next visit', 'Done today', "Today's visits", 'Unscheduled jobs']);
      await pointer('pointerdown', handle, {pointerType: 'mouse', button: 0, clientX: 5, clientY: 5});
      await pointer('pointermove', window, {pointerType: 'mouse', clientX: 400, clientY: 900});
      await act(async () => { document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
      expect(board()?.querySelector('.today-widget--drop')).toBeNull();
      // Escape put the widget back and left arranging on.
      expect(bar()).not.toBeNull();
      expect(headings()).toEqual(['Next visit', 'Done today', "Today's visits", 'Unscheduled jobs']);
    });
  });
});

describe('reports added for everyone (ADR 0041 §5)', () => {
  const scope: CardLayoutScope = {workspaceId: 'ws1', memberId: 'usr-ana', appId: 'platform.fieldservice:jobs'};
  const appId = 'platform.fieldservice:jobs';
  const uuid = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
  const report = (n: number, name: string, visibility: Report['visibility'] = 'workspace'): Report => ({id: uuid(n), name, description: null, query: 'SELECT name FROM x', chart: 'table', labelColumn: null, valueColumn: null, visibility, owner: null, version: 1, updatedAt: '2026-12-01T10:00:00Z', canEdit: true, ownerPlugin: null});
  const added = (n: number, name: string): AppCardContribution => ({id: `@report:${uuid(n)}`, plugin: 'platform.reports', label: name, presentation: 'report', route: `/reports/${uuid(n)}`, workspace: true});
  const plugin = () => [card('next_visit', 'next', {label: 'Next visit'}), card('done_today', 'count', {label: 'Done today'})];
  const rowsAnswer: CardBody = {presentation: 'report', report: {id: uuid(1), name: 'Overdue', chart: 'table', labelColumn: null, valueColumn: null}, columns: [], rows: []};
  const sheet = () => document.querySelector<HTMLElement>('[role="dialog"]');
  const section = () => sheet()?.querySelector<HTMLElement>('.today-workspace-cards');
  const plain = (value: string | null | undefined) => (value ?? '').replace(/[\u2068\u2069]/g, '');
  const named = (label: string) => Array.from(sheet()?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(element => plain(element.getAttribute('aria-label')) === label);
  const addButton = () => Array.from(section()?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(element => element.textContent === 'Add for everyone');
  const select = () => section()?.querySelector('select');
  const announced = () => plain(container?.querySelector('p.sr-only[role="status"]')?.textContent);
  const alert = () => plain(sheet()?.querySelector('[role="alert"]')?.textContent);
  const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

  function management(reports: Report[] | Error = [report(1, 'Overdue'), report(2, 'Mine only', 'private'), report(3, 'Quotes sent')], cards: Partial<WorkspaceCardsClient> = {}) {
    const client = {add: vi.fn(async () => undefined), remove: vi.fn(async () => undefined), ...cards};
    const manage: WorkspaceCardsManagement = {appId, client, reports: vi.fn(async () => { if (reports instanceof Error) throw reports; return reports; }), onChanged: vi.fn()};
    return {manage, client};
  }

  async function mountWith(cards: AppCardContribution[], manage?: WorkspaceCardsManagement) {
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<TodayCards cards={cards} client={client({[`@report:${uuid(1)}`]: rowsAnswer})} describe={describeVisit} userName={userName} onNavigate={vi.fn()} layoutScope={scope} layouts={unserved()} manage={manage} />);
    });
    await settle();
    await act(async () => { container?.querySelector<HTMLButtonElement>('.today-toolbar button')?.click(); });
    await settle();
    await act(async () => { Array.from(container?.querySelectorAll<HTMLButtonElement>('.today-editbar button') ?? []).find(element => element.textContent === 'Add widget')?.click(); });
    await settle();
  }

  it('is not offered to a member who cannot manage reports', async () => {
    await mountWith([...plugin(), added(1, 'Overdue')]);
    expect(sheet()).not.toBeNull();
    expect(section()).toBeNull();
    expect(named('Remove Overdue for everyone')).toBeUndefined();
  });

  it('offers only reports shared with the workspace that are not already here', async () => {
    const {manage} = management();
    await mountWith([...plugin(), added(1, 'Overdue')], manage);
    expect(plain(section()?.querySelector('h3')?.textContent)).toBe('Reports for everyone');
    expect(Array.from(select()?.options ?? []).map(option => option.textContent)).toEqual(['Quotes sent']);
    expect(section()?.querySelector('label')?.textContent).toBe('Report');
    // The added report is listed and can be taken off; the plugin's cards cannot.
    expect(Array.from(section()?.querySelectorAll('.today-add__name') ?? []).map(element => element.textContent)).toEqual(['Overdue']);
    expect(named('Remove Overdue for everyone')).toBeDefined();
    expect(named('Remove Done today for everyone')).toBeUndefined();
  });

  it('marks a removed report for everyone when bringing it back', async () => {
    const {manage} = management();
    await mountWith([...plugin(), added(1, 'Overdue')], manage);
    await act(async () => { document.querySelector<HTMLButtonElement>('.ui-modal__close')?.click(); });
    await act(async () => { Array.from(document.querySelectorAll<HTMLButtonElement>('button')).find(element => plain(element.getAttribute('aria-label')) === 'Remove Overdue')?.click(); });
    await act(async () => { Array.from(container?.querySelectorAll<HTMLButtonElement>('.today-editbar button') ?? []).find(element => element.textContent === 'Add widget')?.click(); });
    await settle();
    const hidden = sheet()?.querySelector('.today-add__list .today-add__item');
    expect(hidden?.textContent).toContain('Overdue');
    expect(hidden?.textContent).toContain('For everyone');
  });

  it('adds the chosen report for everyone, says so and reads the cards again', async () => {
    const {manage, client: cards} = management([report(1, 'Overdue'), report(3, 'Quotes sent')]);
    await mountWith(plugin(), manage);
    await act(async () => {
      const field = select();
      if (field) field.value = uuid(3);
      field?.dispatchEvent(new Event('change', {bubbles: true}));
    });
    await act(async () => { addButton()?.click(); });
    await settle();
    expect(cards.add).toHaveBeenCalledWith(appId, uuid(3));
    expect(announced()).toBe('Quotes sent added for everyone. It appears in a moment.');
    expect(manage.onChanged).toHaveBeenCalledTimes(1);
  });

  it('says why a report could not be added, and reads nothing again', async () => {
    const {manage} = management([report(1, 'Overdue')], {add: vi.fn(async () => { throw new WorkspaceCardError('private'); })});
    await mountWith(plugin(), manage);
    await act(async () => { addButton()?.click(); });
    await settle();
    expect(alert()).toBe('Overdue is no longer shared with the workspace. Share it from Reports first.');
    expect(select()?.getAttribute('aria-invalid')).toBe('true');
    expect(manage.onChanged).not.toHaveBeenCalled();
  });

  it('takes an added report off for everyone, keeping the report', async () => {
    const {manage, client: cards} = management();
    await mountWith([...plugin(), added(1, 'Overdue')], manage);
    await act(async () => { named('Remove Overdue for everyone')?.click(); });
    await settle();
    expect(cards.remove).toHaveBeenCalledWith(appId, uuid(1));
    expect(announced()).toBe('Overdue removed for everyone. The report is kept.');
    expect(manage.onChanged).toHaveBeenCalledTimes(1);
  });

  it('says when a report could not be taken off', async () => {
    const {manage} = management(undefined, {remove: vi.fn(async () => { throw new WorkspaceCardError('denied'); })});
    await mountWith([...plugin(), added(1, 'Overdue')], manage);
    await act(async () => { named('Remove Overdue for everyone')?.click(); });
    await settle();
    expect(alert()).toBe('You can no longer manage reports, so this could not be changed.');
    expect(manage.onChanged).not.toHaveBeenCalled();
  });

  it('offers no more once the app holds ten', async () => {
    const {manage} = management(Array.from({length: 11}, (_, index) => report(index + 1, `Report ${index + 1}`)));
    await mountWith([...plugin(), ...Array.from({length: 10}, (_, index) => added(index + 1, `Report ${index + 1}`))], manage);
    expect(select()).toBeNull();
    expect(plain(section()?.textContent)).toContain('This app holds 10 reports for everyone, the most it can.');
  });

  it('says when no report is shared with the workspace', async () => {
    const {manage} = management([report(2, 'Mine only', 'private')]);
    await mountWith(plugin(), manage);
    expect(select()).toBeNull();
    expect(plain(section()?.textContent)).toContain('No report is shared with the workspace yet.');
  });

  it('says when the reports cannot be read, and tries again', async () => {
    const {manage} = management(new Error('offline'));
    await mountWith(plugin(), manage);
    expect(plain(section()?.textContent)).toContain('Your reports could not be loaded.');
    const retry = Array.from(section()?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(element => element.textContent === 'Try again');
    await act(async () => { retry?.click(); });
    await settle();
    expect(manage.reports).toHaveBeenCalledTimes(2);
  });

  it('can be arranged to add a first report to an app with no cards of its own', async () => {
    const {manage} = management();
    await mountWith([], manage);
    expect(Array.from(select()?.options ?? []).map(option => option.textContent)).toEqual(['Overdue', 'Quotes sent']);
    expect(container?.querySelector('.today-cards')).toBeNull();
    expect(container?.querySelector('.today-cards__all-hidden')).toBeNull();
  });

  it('renders report names as text, never as markup', async () => {
    const {manage} = management([report(1, '<img src=x onerror=alert(1)>')]);
    await mountWith(plugin(), manage);
    expect(select()?.options[0]?.textContent).toBe('<img src=x onerror=alert(1)>');
    expect(section()?.querySelector('img')).toBeNull();
  });
});

describe('My day: quick actions on the next card (ADR 0041 §8)', () => {
  const now = new Date();
  const at = (hours: number, minutes: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate(), hours, minutes).toISOString();
  const record = (status: string, version: number) => ({
    id: 'vis1', name: 'Leak under the sink', route: `/o/${visit}/vis1`, version, address: lisbon,
    fields: [
      {key: 'platform.fieldservice:scheduled_start', label: 'Start', value: at(10, 30)},
      {key: 'platform.fieldservice:scheduled_end', label: 'End', value: at(11, 30)},
      {key: 'platform.fieldservice:status', label: 'Status', value: status},
    ],
    through: [
      {key: 'platform.fieldservice:client_name', label: 'Client name', type: 'text', value: 'João Ferreira'},
      {key: 'platform.fieldservice:instructions', label: 'Instructions', type: 'long_text', value: 'Key with the neighbour.\nStopcock under the stairs.'},
    ],
  });
  const before: CardBody = {presentation: 'next', record: record('scheduled', 3), actions: [
    {name: 'on_my_way', label: 'On my way', fields: []},
    {name: 'start', label: 'Start', fields: []},
  ]};
  const checklist = (done: boolean, version = 1) => ({object: 'platform.fieldservice:checklist_item', done: 'platform.fieldservice:done', items: [
    {id: 'chk1', name: 'Close the stopcock', done, required: true, version, editable: true},
    {id: 'chk2', name: 'Photo of the meter', done: false, required: false, version: 1, editable: false},
  ]});
  const started = (done = false, version = 1): CardBody => ({presentation: 'next', record: record('in_progress', 4), actions: [
    {name: 'done', label: 'Done', fields: [{key: 'platform.fieldservice:completion_notes', label: 'Completion notes', type: 'long_text'}]},
  ], checklist: checklist(done, version)});

  /** A host whose next card answers `answers` in turn, the last one from then on. */
  function host(answers: CardBody[], overrides: Partial<DashboardCardsClient> = {}) {
    let index = 0;
    const next = () => answers[Math.min(index, answers.length - 1)] as CardBody;
    return {
      card: vi.fn(async () => next()),
      runAction: vi.fn(async () => { index += 1; }),
      tick: vi.fn(async () => { index += 1; }),
      ...overrides,
    };
  }
  const settle = async () => { await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); }); };
  const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
  const next = () => section('next_visit');
  const buttons = () => Array.from(next()?.querySelectorAll<HTMLElement>('.today-next__actions a, .today-next__actions button') ?? []).map(element => element.textContent);

  describe('On my way opens Messages (ADR 0041 §9)', () => {
    const withMessage: CardBody = {presentation: 'next', record: record('scheduled', 3), actions: [
      {name: 'on_my_way', label: 'On my way', fields: [], message: true},
      {name: 'start', label: 'Start', fields: []},
    ]};
    const onTheWay: CardBody = {presentation: 'next', record: record('on_the_way', 4), actions: [{name: 'start', label: 'Start', fields: []}]};
    const press = async (label: string) => {
      const button = Array.from(next()?.querySelectorAll('button') ?? []).find(found => found.textContent === label);
      await act(async () => { button?.click(); });
      await settle();
    };
    const notice = () => next()?.querySelector('.today-next__message');
    const phone = (onPhone: boolean, accepted: boolean | 'refused' = true) => {
      vi.spyOn(messageHost, 'onPhone').mockResolvedValue(onPhone);
      return vi.spyOn(messageHost, 'open').mockResolvedValue(accepted === 'refused' ? 'refused' : accepted ? 'opened' : 'not_opened');
    };

    it('on the phone, saves the status, then opens the sms link with the prepared text encoded', async () => {
      const opened = phone(true);
      const order: string[] = [];
      const client = host([withMessage, onTheWay], {
        prepareMessage: vi.fn(async () => { order.push('prepare'); return {status: 'ready' as const, to: '+351912345678', body: 'Hi Maria, Ada from Tuga & Co is on the way.'}; }),
      });
      opened.mockImplementation(async () => { order.push('open'); return 'opened' as const; });
      const advance = client.runAction;
      client.runAction = vi.fn(async (...args: Parameters<typeof advance>) => { order.push('run'); await advance(...args); });
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(order).toEqual(['run', 'prepare', 'open']);
      expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 3, {});
      expect(client.prepareMessage).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 'en');
      // The shell is handed the number and the text; it builds the link itself.
      expect(opened).toHaveBeenCalledWith('+351912345678', 'Hi Maria, Ada from Tuga & Co is on the way.');
      // The notice says nothing was sent, and keeps a way back to Messages:
      // a button that asks the shell again, never a link the web built.
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
      expect(notice()?.querySelector('a')).toBeNull();
      expect(notice()?.querySelector('button')?.textContent).toBe('Open Messages');
      expect(plain(next()?.querySelector('p[aria-live="polite"]')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
      // The card shows the visit as it is now.
      expect(buttons()).toEqual(['Navigate', 'Start']);
    });

    it('says the text is ready only when the phone took it; otherwise it offers the link without saying so', async () => {
      const opened = phone(true, false);
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678', body: 'Hi Maria'}))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(opened).toHaveBeenCalledTimes(1);
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. Your message is written. Open Messages to read it and send it; nothing is sent until you do.');
      expect(notice()?.textContent).not.toContain('ready in Messages');
      expect(notice()?.querySelector('a')).toBeNull();
      // Open Messages asks the shell again with the same number and text,
      // and says the text is ready once the phone takes it.
      opened.mockResolvedValue('opened');
      await act(async () => { notice()?.querySelector('button')?.click(); });
      await settle();
      expect(opened).toHaveBeenCalledTimes(2);
      expect(opened).toHaveBeenLastCalledWith('+351912345678', 'Hi Maria');
      expect(client.prepareMessage).toHaveBeenCalledTimes(1);
      expect(client.runAction).toHaveBeenCalledTimes(1);
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
    });

    it('says the message could not be prepared, with no button that cannot work, when the shell refuses the text', async () => {
      const opened = phone(true, 'refused');
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678', body: 'Hi Maria'}))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(opened).toHaveBeenCalledTimes(1);
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. The message could not be prepared.');
      // Asking the shell again, or preparing the same text again, would be refused the same way.
      expect(notice()?.querySelector('a, button')).toBeNull();
    });

    it('offers to prepare the message again when it could not be, without running the action again', async () => {
      const opened = phone(true);
      let attempts = 0;
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => {
        attempts += 1;
        if (attempts === 1) throw new ObjectsApiError('unavailable');
        return {status: 'ready' as const, to: '+351912345678', body: 'Hi Maria'};
      })});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. The message could not be prepared.');
      const again = notice()?.querySelector('button');
      expect(again?.textContent).toBe('Prepare message');
      await act(async () => { again?.click(); });
      await settle();
      expect(client.prepareMessage).toHaveBeenCalledTimes(2);
      expect(client.prepareMessage).toHaveBeenLastCalledWith(visit, 'vis1', 'on_my_way', 'en');
      expect(client.runAction).toHaveBeenCalledTimes(1);
      expect(opened).toHaveBeenCalledTimes(1);
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
      expect(plain(notice()?.querySelector('[aria-live="polite"]')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
    });

    it('opens Messages once, however often the action or Open Messages is pressed while it is in flight', async () => {
      const opened = phone(true);
      let release: (value: {status: 'ready'; to: string; body: string}) => void = () => {};
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(() => new Promise<{status: 'ready'; to: string; body: string}>(resolve => { release = resolve; }))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      await press('On my way');
      await press('Start');
      expect(client.runAction).toHaveBeenCalledTimes(1);
      expect(client.prepareMessage).toHaveBeenCalledTimes(1);
      let taken: (value: 'opened' | 'not_opened') => void = () => {};
      opened.mockImplementation(() => new Promise<'opened' | 'not_opened'>(resolve => { taken = resolve; }));
      await act(async () => { release({status: 'ready', to: '+351912345678', body: 'Hi Maria'}); });
      await settle();
      expect(opened).toHaveBeenCalledTimes(1);
      await act(async () => { taken('not_opened'); });
      await settle();
      // The fallback button, pressed twice at once, asks the shell once.
      const reopen = notice()?.querySelector('button');
      await act(async () => { reopen?.click(); reopen?.click(); });
      await settle();
      expect(opened).toHaveBeenCalledTimes(2);
      await act(async () => { taken('opened'); });
      await settle();
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
    });

    it('tells a record that is not on this device, and a text that cannot be written, from no number', async () => {
      const opened = phone(true);
      for (const [status, text] of [
        ['not_here', 'Saved. No message could be prepared: the recipient\'s details are not on this device. Connect and sync, then send your own message.'],
        ['unprepared', 'Saved. No message could be prepared: the message text needs attention. Ask someone who manages the workspace to check it.'],
      ] as const) {
        const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status}))});
        await mount([card('next_visit', 'next')], client);
        await press('On my way');
        expect(plain(notice()?.querySelector('p')?.textContent)).toBe(text);
        expect(notice()?.querySelector('a, button')).toBeNull();
        act(() => root?.unmount());
        container?.remove();
      }
      expect(opened).not.toHaveBeenCalled();
    });

    it('with a Confirm step, opens Messages only once the action is confirmed and saved', async () => {
      const opened = phone(true);
      const confirming: CardBody = {presentation: 'next', record: record('scheduled', 3), actions: [{name: 'on_my_way', label: 'On my way', fields: [], confirm: true, message: true}]};
      const client = host([confirming, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678', body: 'Hi Maria'}))});
      await mount([card('next_visit', 'next')], client);
      const first = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
      await act(async () => { first()?.click(); });
      await settle();
      // The first press only asks: nothing is saved, written or opened.
      expect(plain(first()?.textContent)).toBe('Confirm');
      expect(client.runAction).not.toHaveBeenCalled();
      expect(client.prepareMessage).not.toHaveBeenCalled();
      expect(opened).not.toHaveBeenCalled();
      await act(async () => { first()?.click(); });
      await settle();
      expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 3, {});
      expect(opened).toHaveBeenCalledWith('+351912345678', 'Hi Maria');
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Your message is ready in Messages. Nothing is sent until you send it.');
    });

    it('keeps the card busy while the message is prepared, through a background refresh', async () => {
      phone(true);
      let ready: (value: {status: 'no_number'}) => void = () => undefined;
      const client = host([withMessage], {prepareMessage: vi.fn(() => new Promise<{status: 'no_number'}>(resolve => { ready = resolve; }))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(client.prepareMessage).toHaveBeenCalledTimes(1);
      // The card is read again while the message is still being prepared.
      await act(async () => {
        root?.render(<TodayCards cards={[card('next_visit', 'next')]} client={client} describe={(apiName: string) => describeVisit(apiName)} userName={userName} onNavigate={vi.fn()} layouts={unserved()} />);
      });
      await settle();
      expect(next()?.querySelector('.today-next__quick button[aria-busy="true"]')).not.toBeNull();
      await act(async () => { ready({status: 'no_number'}); });
      await settle();
      expect(next()?.querySelector('.today-next__quick button[aria-busy="true"]')).toBeNull();
    });

    it('on the web, only saves the status', async () => {
      const opened = phone(false);
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678', body: 'Hi'}))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 3, {});
      expect(client.prepareMessage).not.toHaveBeenCalled();
      expect(opened).not.toHaveBeenCalled();
      expect(notice()).toBeNull();
      expect(plain(next()?.querySelector('p[aria-live="polite"]')?.textContent)).toBe('On my way: saved.');
    });

    it('says no message could be prepared when there is no number, with the status still saved', async () => {
      const opened = phone(true);
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'no_number' as const}))});
      await mount([card('next_visit', 'next')], client);
      await press('On my way');
      expect(client.runAction).toHaveBeenCalledTimes(1);
      expect(opened).not.toHaveBeenCalled();
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. No message could be prepared: there is no phone number you can see to send it to.');
      expect(notice()?.querySelector('a, button')).toBeNull();
      expect(buttons()).toEqual(['Navigate', 'Start']);
    });

    it('opens nothing when the answer is not a number and a text, or cannot be had', async () => {
      const opened = phone(true);
      // A number that is no number never reaches the phone, and is not "no number" either: it is an error.
      const odd = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'ready' as const, to: '+351912345678,+1999&body=x', body: 'Hi'}))});
      await mount([card('next_visit', 'next')], odd);
      await press('On my way');
      expect(opened).not.toHaveBeenCalled();
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. The message could not be prepared.');
      act(() => root?.unmount());
      container?.remove();
      const failing = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => { throw new ObjectsApiError('unavailable'); })});
      await mount([card('next_visit', 'next')], failing);
      await press('On my way');
      expect(failing.runAction).toHaveBeenCalledTimes(1);
      expect(opened).not.toHaveBeenCalled();
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Saved. The message could not be prepared.');
    });

    it('prepares no message when the action is refused, or prepares none', async () => {
      const opened = phone(true);
      const refused = host([withMessage], {runAction: vi.fn(async () => { throw new ObjectsApiError('denied'); }), prepareMessage: vi.fn(async () => ({status: 'no_number' as const}))});
      await mount([card('next_visit', 'next')], refused);
      await press('On my way');
      expect(refused.prepareMessage).not.toHaveBeenCalled();
      await press('Start');
      expect(refused.prepareMessage).not.toHaveBeenCalled();
      expect(opened).not.toHaveBeenCalled();
      expect(notice()).toBeNull();
    });

    it('names the fields every record has in the app\'s language', async () => {
      container = document.createElement('div');
      document.body.append(container);
      root = createRoot(container);
      await act(async () => { root?.render(<LanguageProvider preferred={['pt-PT']}><TodayCards cards={[card('unscheduled_jobs', 'list')]} client={client()} describe={async () => { throw new Error('none'); }} userName={userName} onNavigate={vi.fn()} layouts={unserved()} /></LanguageProvider>); });
      const names = () => [...container?.querySelectorAll('dt') ?? []].map(name => name.textContent);
      for (let index = 0; index < 400 && !names().includes('Criado'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
      expect(names()).toEqual(['Proprietário', 'Criado']);
    });

    it('asks for the text in the member\'s language, and says so in European Portuguese', async () => {
      const opened = phone(true);
      const client = host([withMessage, onTheWay], {prepareMessage: vi.fn(async (_object: string, _record: string, _action: string, locale: string) => locale === 'pt-PT' ? {status: 'ready' as const, to: '+351912345678', body: 'Olá Maria, daqui Ada (Tuga). Estou a caminho.'} : {status: 'no_number' as const})});
      container = document.createElement('div');
      document.body.append(container);
      root = createRoot(container);
      await act(async () => { root?.render(<LanguageProvider preferred={['pt-PT']}><TodayCards cards={[card('next_visit', 'next')]} client={client} describe={describeVisit} userName={userName} onNavigate={vi.fn()} layouts={unserved()} /></LanguageProvider>); });
      for (let index = 0; index < 400 && !next()?.textContent?.includes('Navegar'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
      await press('On my way');
      expect(client.prepareMessage).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 'pt-PT');
      expect(opened).toHaveBeenCalledWith('+351912345678', 'Olá Maria, daqui Ada (Tuga). Estou a caminho.');
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('A sua mensagem está pronta na aplicação Mensagens. Nada é enviado até a enviar.');
      expect(notice()?.querySelector('button')?.textContent).toBe('Abrir Mensagens');
      act(() => root?.unmount());
      container?.remove();
      const none = host([withMessage, onTheWay], {prepareMessage: vi.fn(async () => ({status: 'no_number' as const}))});
      container = document.createElement('div');
      document.body.append(container);
      root = createRoot(container);
      await act(async () => { root?.render(<LanguageProvider preferred={['pt-PT']}><TodayCards cards={[card('next_visit', 'next')]} client={none} describe={describeVisit} userName={userName} onNavigate={vi.fn()} layouts={unserved()} /></LanguageProvider>); });
      for (let index = 0; index < 400 && !next()?.textContent?.includes('Navegar'); index += 1) await act(async () => { await new Promise(resolve => setTimeout(resolve, 25)); });
      await press('On my way');
      expect(plain(notice()?.querySelector('p')?.textContent)).toBe('Guardado. Não foi possível preparar a mensagem: não tem acesso a nenhum número de telefone para onde a enviar.');
    });
  });

  it('offers Navigate, On my way and Start on a scheduled visit, under its period', async () => {
    await mount([card('next_visit', 'next', {label: 'Next visit'})], host([before]));
    expect(buttons()).toEqual(['Navigate', 'On my way', 'Start']);
    const navigate = next()?.querySelector<HTMLAnchorElement>('a.today-action--navigate');
    expect(new URL(navigate?.href ?? '').searchParams.get('daddr')).toBe('Rua Augusta 100, Lisboa, 1100-053, PT');
    expect(navigate?.target).toBe('_blank');
    // The start and end read as one period, in the member's locale; the rest stay fields.
    expect(next()?.querySelector('.today-next__period')?.textContent).toMatch(/^10:30\s?(AM)? \u2013 11:30\s?(AM)?$/);
    expect(next()?.querySelector('.today-fields')?.textContent).toContain('Scheduled');
    expect(next()?.querySelector('.today-fields')?.textContent).not.toContain('Start');
    expect(next()?.querySelector('.today-checklist')).toBeNull();
  });

  it('offers Call beside Navigate when the card has a number, as a link to the dialler', async () => {
    const called: CardBody = {...before, record: {...before.record!, call: {number: '+351912345678', name: 'Maria Silva'}}};
    await mount([card('next_visit', 'next')], host([called]));
    expect(buttons().map(plain)).toEqual(['Navigate', 'Call Maria Silva', 'On my way', 'Start']);
    const call = next()?.querySelector<HTMLAnchorElement>('a.today-action--call');
    expect(call?.getAttribute('href')).toBe('tel:+351912345678');
    expect(call?.hasAttribute('target')).toBe(false);
    // Navigate stays the one strong button.
    expect(Array.from(next()?.querySelectorAll('.today-next__actions .ui-button--primary') ?? []).map(button => button.textContent)).toEqual(['Navigate']);
  });

  it('says whose number Call dials, and shows it when it is not whom the card names', async () => {
    const through = [{key: 'client_name', label: 'Client name', type: 'text', value: 'João Pereira'}];
    const dial = async (call: {number: string; name?: string}) => {
      await mount([card('next_visit', 'next')], host([{...before, record: {...before.record!, through, call}}]));
      const link = next()?.querySelector<HTMLAnchorElement>('a.today-action--call');
      const said = [plain(link?.textContent), link?.getAttribute('aria-label')];
      act(() => root?.unmount());
      container?.remove();
      return said;
    };
    expect(await dial({number: '+351914222333', name: 'João Pereira'})).toEqual(['Call', 'Call João Pereira']);
    expect(await dial({number: '+351912345678', name: 'Maria Silva'})).toEqual(['Call Maria Silva', 'Call Maria Silva']);
    // Nobody's name to give: the number itself.
    expect(await dial({number: '+351912345678'})).toEqual(['Call +351912345678', 'Call +351912345678']);
  });

  it('offers Call alone, with neither an address nor an action, and nothing without a number', async () => {
    const bare = (number: string): CardBody => ({presentation: 'next', record: {id: 'vis9', name: 'Visit', route: null, fields: [], call: {number}}});
    await mount([card('next_visit', 'next')], host([bare('+351912345678')]));
    expect(next()?.querySelector('.today-next__actions a')?.getAttribute('href')).toBe('tel:+351912345678');
    act(() => root?.unmount());
    container?.remove();
    await mount([card('next_visit', 'next')], host([bare('none')]));
    expect(next()?.querySelector('.today-next__actions')).toBeNull();
  });

  it('shows the client and the job\'s instructions, the period on the label\'s row and the address on one line', async () => {
    await mount([card('next_visit', 'next', {label: 'Next visit', description: 'The next visit assigned to you'})], host([before]));
    // The period shares the label's row; with actions, the description gives way.
    const row = next()?.querySelector('.today-card__header .today-card__row');
    expect(row?.querySelector('h2')?.textContent).toBe('Next visit');
    expect(row?.querySelector('.today-next__period')).not.toBeNull();
    expect(next()?.querySelector('.today-card__description')).toBeNull();
    // Through the job: its client under the name, its instructions as a note, as text.
    expect(next()?.querySelector('.today-next__through')?.textContent).toBe('João Ferreira');
    expect(next()?.querySelector('.today-next__through')?.getAttribute('aria-label')).toBe('Client name: João Ferreira');
    const note = next()?.querySelector('.today-next__note');
    expect(note?.textContent).toBe('Key with the neighbour.\nStopcock under the stairs.');
    expect(note?.querySelector('*')).toBeNull();
    expect(next()?.querySelectorAll('.today-next__address .today-next__line')).toHaveLength(1);
  });

  it('keeps the description on a next card with no actions', async () => {
    await mount([card('next_visit', 'next', {label: 'Next visit', description: 'The next visit assigned to you'})], host([{presentation: 'next', record: record('done', 5)}]));
    expect(next()?.querySelector('.today-card__description')?.textContent).toBe('The next visit assigned to you');
  });

  it('runs Start as the member, then shows the checklist and Done', async () => {
    const client = host([before, started()]);
    await mount([card('next_visit', 'next')], client);
    const start = Array.from(next()?.querySelectorAll('button') ?? []).find(button => button.textContent === 'Start');
    await act(async () => { start?.click(); });
    await settle();
    expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'start', 3, {});
    expect(client.card).toHaveBeenCalledTimes(2);
    expect(buttons()).toEqual(['Navigate', 'Done']);
    const items = Array.from(next()?.querySelectorAll('.today-checklist__item') ?? []);
    expect(items.map(item => item.textContent)).toEqual(['Close the stopcockRequired', 'Photo of the meterNot done yet']);
    expect(plain(next()?.querySelector('.today-checklist__title')?.textContent)).toBe('Checklist: 0 of 2 done');
    // An item the member may not edit has no checkbox to press.
    expect(items[0]?.querySelector('input[type="checkbox"]')).not.toBeNull();
    expect(items[1]?.querySelector('input')).toBeNull();
    expect(plain(next()?.querySelector('[aria-live="polite"]')?.textContent)).toBe('Start: saved.');
  });

  it('ticks an item as the member, at the version it read', async () => {
    const client = host([started(false), started(true, 2)]);
    await mount([card('next_visit', 'next')], client);
    const box = next()?.querySelector<HTMLInputElement>('input[type="checkbox"]');
    expect(box?.checked).toBe(false);
    await act(async () => { box?.click(); });
    await settle();
    expect(client.tick).toHaveBeenCalledWith('platform.fieldservice:checklist_item', 'chk1', 'platform.fieldservice:done', true, 1);
    expect(next()?.querySelector<HTMLInputElement>('input[type="checkbox"]')?.checked).toBe(true);
    expect(plain(next()?.querySelector('.today-checklist__title')?.textContent)).toBe('Checklist: 1 of 2 done');
  });

  it('asks Done\'s notes, and shows a refusal in the member\'s language with the rule\'s message', async () => {
    const refusal = new ObjectsApiError('invalid', 'validation.failed', [{field: 'platform.fieldservice:status', code: 'records.validation_rule', detail: 'Tick every required checklist item before marking the visit done.'}]);
    const client = host([started()], {runAction: vi.fn(async () => { throw refusal; })});
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<LanguageProvider preferred={['pt-PT']}><TodayCards cards={[card('next_visit', 'next')]} client={client} describe={describeVisit} userName={userName} onNavigate={vi.fn()} layouts={unserved()} /></LanguageProvider>);
    });
    for (let index = 0; index < 400 && !container.textContent?.includes('Navegar'); index += 1) await settle();
    const done = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    await act(async () => { done()?.click(); });
    // The notes come first: nothing is run until the member confirms.
    expect(client.runAction).not.toHaveBeenCalled();
    const notes = next()?.querySelector<HTMLTextAreaElement>('textarea');
    expect(next()?.querySelector(`label[for="${notes?.id}"]`)?.textContent).toBe('Completion notes');
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
      setter?.call(notes, 'Replaced the trap');
      notes?.dispatchEvent(new Event('input', {bubbles: true}));
    });
    // A translated verb on its own, never joined to the action's label.
    expect(plain(done()?.textContent)).toBe('Confirmar');
    expect(next()?.querySelector('.today-next__form')?.getAttribute('aria-label')).toBe('Done');
    await act(async () => { done()?.click(); });
    await settle();
    expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'done', 4, {'platform.fieldservice:completion_notes': 'Replaced the trap'});
    const alert = next()?.querySelector('[role="alert"]');
    expect(alert?.querySelector('p')?.textContent).toBe('Não foi guardado:');
    expect(alert?.querySelector('li')?.textContent).toBe('Tick every required checklist item before marking the visit done.');
    expect(done()?.getAttribute('aria-describedby')).toBe(alert?.id);
  });

  it('names the field an action still needs, in the member\'s language', async () => {
    const refusal = new ObjectsApiError('invalid', 'validation.failed', [{field: 'platform.fieldservice:status', code: 'records.value_required', detail: 'Status is required'}]);
    const client = host([started()], {runAction: vi.fn(async () => { throw refusal; })});
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(<LanguageProvider preferred={['pt-PT']}><TodayCards cards={[card('next_visit', 'next')]} client={client} describe={describeVisit} userName={userName} onNavigate={vi.fn()} layouts={unserved()} /></LanguageProvider>);
    });
    for (let index = 0; index < 400 && !container.textContent?.includes('Navegar'); index += 1) await settle();
    const done = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    await act(async () => { done()?.click(); });
    await act(async () => { done()?.click(); });
    await settle();
    const status = visitDescription.fields.find(field => field.apiName === 'platform.fieldservice:status')?.label;
    expect(status).toBeTruthy();
    expect(plain(next()?.querySelector('[role="alert"] li')?.textContent)).toBe(`${status}: Este campo é obrigatório.`);
  });

  it('keeps what was typed for the same record while the phone was locked for a moment, out of sight', async () => {
    const answers: {now: CardBody | DashboardCardsError} = {now: started()};
    const client = {...host([started()]), card: vi.fn(async () => { if (answers.now instanceof Error) throw answers.now; return answers.now; })};
    await mount([card('next_visit', 'next')], client);
    const done = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    const notes = () => next()?.querySelector<HTMLTextAreaElement>('textarea');
    await act(async () => { done()?.click(); });
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(notes(), 'Replaced the trap');
      notes()?.dispatchEvent(new Event('input', {bubbles: true}));
    });
    const again = async (answer: CardBody | DashboardCardsError) => {
      answers.now = answer;
      await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); });
      await settle();
    };
    await again(new DashboardCardsError('locked'));
    expect(notes()).toBeNull();
    expect(container?.innerHTML).not.toContain('Replaced the trap');
    await again(started());
    expect(notes()?.value).toBe('Replaced the trap');
    // Another record starts with nothing.
    await again(new DashboardCardsError('locked'));
    const other = started();
    if (other.presentation === 'next' && other.record) other.record = {...other.record, id: 'vis9'};
    await again(other);
    expect(notes()).toBeNull();
    // Nor does what was sent come back.
    await act(async () => { done()?.click(); });
    await act(async () => { done()?.click(); });
    await settle();
    await again(new DashboardCardsError('locked'));
    await again(other);
    expect(notes()).toBeNull();
  });

  describe('while the card changes under what the member does', () => {
    const answered = (id: string, name = 'Boiler service'): CardBody => {
      const body = started();
      if (body.presentation === 'next' && body.record) body.record = {...body.record, id, name};
      return body;
    };
    const locked = new DashboardCardsError('locked');
    const button = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    const notes = () => next()?.querySelector<HTMLTextAreaElement>('textarea');
    const press = async () => { await act(async () => { button()?.click(); }); await settle(); };
    const type = (text: string) => act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(notes(), text);
      notes()?.dispatchEvent(new Event('input', {bubbles: true}));
    });
    async function opened(runAction = vi.fn(async (..._given: unknown[]) => undefined), scope?: CardLayoutScope) {
      const answers: {now: CardBody | DashboardCardsError} = {now: answered('vis1')};
      const client = {...host([started()]), runAction, card: vi.fn(async () => { if (answers.now instanceof Error) throw answers.now; return answers.now; })};
      await mount([card('next_visit', 'next')], client, vi.fn(), scope);
      const again = async (answer: CardBody | DashboardCardsError) => {
        answers.now = answer;
        await act(async () => { window.dispatchEvent(new Event(arrivalStartedEvent)); });
        await settle();
      };
      return {client, answers, again};
    }

    it.each([['on screen', false], ['through a lock', true]])('never confirms on one record what was typed for another, %s', async (_name, lock) => {
      const {client, again} = await opened();
      await press();
      await type('Replaced the trap');
      if (lock) await again(locked);
      await again(answered('vis9', 'Radiator check'));
      expect(next()?.textContent).toContain('Radiator check');
      expect(notes()).toBeNull();
      // The first press opens its own empty form; it confirms nothing.
      await press();
      expect(client.runAction).not.toHaveBeenCalled();
      expect(notes()?.value).toBe('');
      await press();
      expect(client.runAction.mock.calls).toEqual([[visit, 'vis9', 'done', 4, {}]]);
      // What was typed for the first is gone, also when it comes back.
      if (lock) await again(locked);
      await again(answered('vis1'));
      expect(notes()).toBeNull();
    });

    it('forgets what was typed once the card has no record', async () => {
      const {again} = await opened();
      await press();
      await type('Replaced the trap');
      await again({presentation: 'next', record: null, actions: []} as unknown as CardBody);
      await again(answered('vis1'));
      expect(notes()).toBeNull();
    });

    it('keeps the member\'s place when the next record takes the card', async () => {
      const {again} = await opened();
      button()?.focus();
      await again(answered('vis9', 'Radiator check'));
      expect(document.activeElement?.textContent).toBe('Radiator check');
    });

    it('does not send again an action that was still out when the phone was locked', async () => {
      let finish: () => void = () => undefined;
      const {client, answers, again} = await opened(vi.fn(() => new Promise<undefined>(resolve => { finish = () => resolve(undefined); })));
      await press();
      await type('Replaced the trap');
      await press();
      await again(locked);
      await again(answered('vis1'));
      expect(button()?.getAttribute('aria-busy')).toBe('true');
      await press();
      expect(client.runAction).toHaveBeenCalledTimes(1);
      // Nor after another record was shown in between.
      await again(answered('vis9'));
      await again(answered('vis1'));
      await press();
      await press();
      expect(client.runAction).toHaveBeenCalledTimes(1);
      await again(locked);
      answers.now = answered('vis1');
      await act(async () => { finish(); });
      await settle();
      // It went through: the card is free again, with nothing left to confirm.
      expect(button()?.getAttribute('aria-busy')).toBeNull();
      expect(plain(button()?.textContent)).toBe('Done');
      expect(notes()).toBeNull();
      expect(client.runAction).toHaveBeenCalledTimes(1);
    });

    it('sends an action pressed twice at once a single time', async () => {
      const {client} = await opened();
      await press();
      await act(async () => { button()?.click(); button()?.click(); });
      await settle();
      expect(client.runAction).toHaveBeenCalledTimes(1);
    });

    it('sends an action without an answer again at the version it was first sent at, so that it cannot land twice', async () => {
      // A host that saved the first one, whose answer never came.
      let version = 4;
      const landed: number[] = [];
      let answers = false;
      const {client, again} = await opened(vi.fn(async (...given: unknown[]) => {
        if (given[3] !== version) throw new ObjectsApiError('conflict', 'records.version_conflict');
        landed.push(version);
        version += 1;
        if (!answers) throw new ObjectsApiError('unavailable');
        return undefined;
      }));
      const now = () => {
        const body = answered('vis1');
        if (body.presentation === 'next' && body.record) body.record = {...body.record, version};
        return body;
      };
      await press();
      await type('Replaced the trap');
      await press();
      expect(button()?.getAttribute('aria-busy')).toBeNull();
      // The card has read the record again before the member tries again.
      await again(locked);
      await again(now());
      await press();
      expect(client.runAction.mock.calls.map(call => call[3])).toEqual([4, 4]);
      expect(landed).toEqual([4]);
      expect(plain(next()?.querySelector('[role="alert"]')?.textContent)).toBe('This may already be saved: the record changed since you pressed. The card now shows it as it is.');
      // Told so, the member may still do it, on the record as it is now.
      answers = true;
      await press();
      expect(landed).toEqual([4, 5]);
    });

    /** A host that saves at the current version and whose first answer is lost, then refuses as `refusals` say. */
    function lossy(refusals: ObjectsApiError[]) {
      const now = {version: 4, landed: 0};
      const run = vi.fn(async (...given: unknown[]) => {
        const refused = now.landed > 0 ? refusals.shift() : undefined;
        if (refused) throw refused;
        if (given[3] !== now.version) throw new ObjectsApiError('conflict', 'records.version_conflict');
        now.version += 1;
        now.landed += 1;
        throw new ObjectsApiError('unavailable');
      });
      const body = () => {
        const next = answered('vis1');
        if (next.presentation === 'next' && next.record) next.record = {...next.record, version: now.version};
        return next;
      };
      return {now, run, body};
    }

    it('still does not land twice when other refusals come between', async () => {
      const between = [
        new ObjectsApiError('conflict', 'storage.workspace_locked'), new ObjectsApiError('conflict', 'storage.key_unavailable'),
        new ObjectsApiError('conflict', 'sync.lease_expired'), new ObjectsApiError('unavailable', 'auth.required'),
        new ObjectsApiError('denied'), new ObjectsApiError('missing'), new ObjectsApiError('unavailable'),
      ];
      const count = between.length;
      const {now, run, body} = lossy(between);
      const {again} = await opened(run);
      await press();
      await press();
      await again(body());
      for (let index = 0; index <= count; index += 1) { await press(); await again(body()); }
      expect(run.mock.calls.map(call => call[3])).toEqual(Array.from({length: count + 2}, () => 4));
      expect(now.landed).toBe(1);
    });

    it.each([['invalid', 'validation.failed'], ['denied', 'permission.denied']] as const)('sends at the version on screen after a first refusal that shows nothing was saved, %s', async (reason, code) => {
      const {client, again} = await opened(vi.fn(async (..._given: unknown[]) => { throw new ObjectsApiError(reason, code, []); }));
      await press();
      await press();
      const later = answered('vis1');
      if (later.presentation === 'next' && later.record) later.record = {...later.record, version: 5};
      await again(later);
      await press();
      expect(client.runAction.mock.calls.map(call => call[3])).toEqual([4, 5]);
    });

    it('remembers an action without an answer when the card is built again, for that member and workspace only', async () => {
      const scope = {workspaceId: 'ws-lost', memberId: 'ada', appId: 'app'};
      const {now, run, body} = lossy([]);
      await opened(run, scope);
      await press();
      await press();
      const rebuilt = async (scopeNow: CardLayoutScope) => {
        act(() => root?.unmount());
        container?.remove();
        await mount([card('next_visit', 'next')], {...host([body()]), runAction: run}, vi.fn(), scopeNow);
        await press();
        await press();
      };
      await rebuilt(scope);
      expect(run.mock.calls.map(call => call[3])).toEqual([4, 4]);
      expect(now.landed).toBe(1);
      await rebuilt({...scope, memberId: 'eva'});
      expect(run.mock.calls.at(-1)?.[3]).toBe(5);
      // Signing out, or a switch of workspace, forgets it (this one was sent at 5, and the record is at 6 now).
      await createDeviceSessionClient(async () => new Response('{}', {status: 500})).signOut().catch(() => undefined);
      await rebuilt({...scope, memberId: 'eva'});
      expect(run.mock.calls.at(-1)?.[3]).toBe(6);
    });

    it('names the record whose action failed after another took the card', async () => {
      let refuse: () => void = () => undefined;
      const {again} = await opened(vi.fn(() => new Promise<undefined>((_resolve, reject) => { refuse = () => reject(new ObjectsApiError('unavailable')); })));
      await press();
      await press();
      await again(answered('vis9', 'Radiator check'));
      await act(async () => { refuse(); });
      await settle();
      expect(plain(next()?.querySelector('p[aria-live="polite"]')?.textContent)).toBe('Boiler service: That could not be saved. Try again in a moment.');
      expect(next()?.querySelector('[role="alert"]')).toBeNull();
    });

    it('says that an action failed when its answer comes after a lock', async () => {
      let refuse: () => void = () => undefined;
      const {again} = await opened(vi.fn(() => new Promise<undefined>((_resolve, reject) => { refuse = () => reject(new ObjectsApiError('unavailable')); })));
      await press();
      await type('Replaced the trap');
      await press();
      await again(locked);
      await again(answered('vis1'));
      await act(async () => { refuse(); });
      await settle();
      expect(next()?.querySelector('[role="alert"]')).not.toBeNull();
      expect(button()?.getAttribute('aria-busy')).toBeNull();
      expect(notes()?.value).toBe('Replaced the trap');
    });
  });

  it('asks for a second press on an action that confirms, even with nothing to ask', async () => {
    const quiet: CardBody = {presentation: 'next', record: record('in_progress', 4), actions: [{name: 'done', label: 'Done', fields: [], confirm: true}], checklist: checklist(false, 1)};
    const client = host([quiet]);
    await mount([card('next_visit', 'next')], client);
    const done = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    await act(async () => { done()?.click(); });
    // The first press asks; nothing is run yet.
    expect(client.runAction).not.toHaveBeenCalled();
    expect(plain(done()?.textContent)).toBe('Confirm');
    // Its name says what is confirmed.
    expect(plain(done()?.getAttribute('aria-label'))).toBe('Confirm Done');
    expect(Array.from(next()?.querySelectorAll('button') ?? []).some(button => button.textContent === 'Cancel')).toBe(true);
    await act(async () => { done()?.click(); });
    await settle();
    expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'done', 4, {});
  });

  it('shows the refusal of a confirmed Done that asks for nothing while a required item is open', async () => {
    const refusal = new ObjectsApiError('invalid', 'validation.failed', [{field: 'platform.fieldservice:status', code: 'records.validation_rule', detail: 'Tick every required checklist item before marking the visit done.'}]);
    const quiet: CardBody = {presentation: 'next', record: record('in_progress', 4), actions: [{name: 'done', label: 'Done', fields: [], confirm: true}], checklist: checklist(false, 1)};
    const client = host([quiet], {runAction: vi.fn(async () => { throw refusal; })});
    await mount([card('next_visit', 'next')], client);
    const done = () => next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    await act(async () => { done()?.click(); });
    await act(async () => { done()?.click(); });
    await settle();
    expect(client.runAction).toHaveBeenCalledTimes(1);
    const alert = next()?.querySelector('[role="alert"]');
    expect(alert?.querySelector('li')?.textContent).toBe('Tick every required checklist item before marking the visit done.');
    // The visit stays in progress with its item unticked; Confirm stays,
    // described by the refusal, as it does for Done with notes.
    expect(plain(next()?.querySelector('.today-checklist__title')?.textContent)).toBe('Checklist: 0 of 2 done');
    expect(plain(done()?.textContent)).toBe('Confirm');
    expect(done()?.getAttribute('aria-describedby')).toBe(alert?.id);
  });

  it('runs an action that does not confirm and asks for nothing at one press', async () => {
    const client = host([before]);
    await mount([card('next_visit', 'next')], client);
    await act(async () => { next()?.querySelector<HTMLButtonElement>('.today-next__quick button')?.click(); });
    await settle();
    expect(client.runAction).toHaveBeenCalledWith(visit, 'vis1', 'on_my_way', 3, {});
  });

  it('clamps a long note to a few lines', async () => {
    const long = {...record('scheduled', 3), through: [{key: 'platform.fieldservice:instructions', label: 'Instructions', type: 'long_text', value: 'Ring twice. '.repeat(420)}]};
    await mount([card('next_visit', 'next')], host([{...before, record: long}]));
    const note = next()?.querySelector('.today-next__note');
    expect(note?.classList.contains('today-next__note--clamped')).toBe(true);
    expect((note?.textContent ?? '').length).toBeLessThanOrEqual(281);
    expect(note?.textContent?.endsWith('…')).toBe(true);
  });

  it('stays busy through a refresh that arrives while the action is still being saved', async () => {
    let finish: () => void = () => undefined;
    const client = host([before], {runAction: vi.fn(() => new Promise<void>(resolve => { finish = resolve; }))});
    await mount([card('next_visit', 'next')], client);
    await act(async () => { next()?.querySelector<HTMLButtonElement>('.today-next__quick button')?.click(); });
    expect(next()?.querySelector('.today-next__quick button')?.getAttribute('aria-busy')).toBe('true');
    // The card is read again in the background (a new describe), while the action is out.
    await act(async () => {
      root?.render(<TodayCards cards={[card('next_visit', 'next')]} client={client} describe={(apiName: string) => describeVisit(apiName)} userName={userName} onNavigate={vi.fn()} layouts={unserved()} />);
    });
    await settle();
    expect(vi.mocked(client.card).mock.calls.length).toBeGreaterThan(1);
    expect(next()?.querySelector('.today-next__quick button')?.getAttribute('aria-busy')).toBe('true');
    await act(async () => { next()?.querySelectorAll<HTMLButtonElement>('.today-next__quick button')[1]?.click(); });
    expect(client.runAction).toHaveBeenCalledTimes(1);
    await act(async () => { finish(); });
    await settle();
    expect(next()?.querySelector('.today-next__quick button')?.getAttribute('aria-busy')).toBeNull();
  });

  it('reads the card again when the record changed or the action is no longer offered', async () => {
    const client = host([before], {runAction: vi.fn(async () => { throw new ObjectsApiError('conflict', 'quick_actions.not_offered'); })});
    await mount([card('next_visit', 'next')], client);
    await act(async () => { Array.from(next()?.querySelectorAll('button') ?? [])[0]?.click(); });
    await settle();
    expect(next()?.querySelector('[role="alert"]')?.textContent).toBe('That is no longer offered on this record. The card now shows it as it is.');
    expect(client.card).toHaveBeenCalledTimes(2);
    client.runAction = vi.fn(async () => { throw new ObjectsApiError('denied'); });
  });

  it('offers no action the host cannot run, nor one without the version it needs', async () => {
    await mount([card('next_visit', 'next')], {card: vi.fn(async () => before)});
    expect(buttons()).toEqual(['Directions', 'Open in Maps']);
    act(() => root?.unmount());
    container?.remove();
    const {version: _version, ...unversioned} = record('scheduled', 3);
    await mount([card('next_visit', 'next')], host([{...before, record: unversioned}]));
    expect(buttons()).toEqual(['Directions', 'Open in Maps']);
  });

  it('keeps the card while an action runs, and says when it could not be saved', async () => {
    let fail: (error: unknown) => void = () => undefined;
    const client = host([before], {runAction: vi.fn(() => new Promise<void>((_resolve, reject) => { fail = reject; }))});
    await mount([card('next_visit', 'next')], client);
    const [onMyWay, start] = Array.from(next()?.querySelectorAll<HTMLButtonElement>('.today-next__quick button') ?? []);
    onMyWay?.focus();
    await act(async () => { onMyWay?.click(); });
    expect(onMyWay?.getAttribute('aria-busy')).toBe('true');
    // Pressed buttons keep focus: they say they are unavailable rather than being disabled.
    expect(onMyWay?.disabled).toBe(false);
    expect(document.activeElement).toBe(onMyWay);
    expect(start?.getAttribute('aria-disabled')).toBe('true');
    await act(async () => { start?.click(); });
    expect(client.runAction).toHaveBeenCalledTimes(1);
    await act(async () => { fail(new ObjectsApiError('unavailable')); });
    await settle();
    expect(next()?.querySelector('[role="alert"]')?.textContent).toBe('That could not be saved. Try again in a moment.');
    expect(start?.getAttribute('aria-disabled')).toBeNull();
  });

  it('stays busy until the card\'s new answer is in', async () => {
    let answer: (body: CardBody) => void = () => undefined;
    const client = host([before]);
    await mount([card('next_visit', 'next')], client);
    client.card = vi.fn(() => new Promise<CardBody>(resolve => { answer = resolve; }));
    const onMyWay = next()?.querySelector<HTMLButtonElement>('.today-next__quick button');
    await act(async () => { onMyWay?.click(); });
    await settle();
    // Saved, but the card has not read its record again yet: still busy.
    expect(client.runAction).toHaveBeenCalledTimes(1);
    expect(next()?.querySelector('.today-next__quick button')?.getAttribute('aria-busy')).toBe('true');
    await act(async () => { next()?.querySelector<HTMLButtonElement>('.today-next__quick button')?.click(); });
    expect(client.runAction).toHaveBeenCalledTimes(1);
    await act(async () => { answer({presentation: 'next', record: record('on_the_way', 4), actions: [{name: 'start', label: 'Start', fields: []}]}); });
    await settle();
    expect(buttons()).toEqual(['Navigate', 'Start']);
    expect(next()?.querySelector('.today-next__quick button')?.getAttribute('aria-busy')).toBeNull();
  });
});
