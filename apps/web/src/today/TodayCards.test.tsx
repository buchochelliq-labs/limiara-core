// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import {ObjectsApiError, type ObjectDescription, type ObjectField} from '../objects/api';
import type {AppCardContribution} from '../shell/types';
import {DashboardCardsError, type CardBody, type DashboardCardsClient} from './api';
import {formatCardValue, orderCards} from './format';
import {TodayCards} from './TodayCards';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | undefined;
let container: HTMLDivElement | undefined;

afterEach(() => {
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
  apiName: visit, label: 'Visit', pluralLabel: 'Visits', description: null, origin: 'plugin', keyPrefix: 'vis', nameLabel: 'Visit', inNavigation: true, sharingModel: 'private', grantHierarchy: true, trackHistory: false, pathField: null, access: {read: true, create: true, edit: true, delete: false, view_all: false, modify_all: false}, version: 1,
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

async function mount(cards: AppCardContribution[], cardsClient: DashboardCardsClient = client(), onNavigate = vi.fn()) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(<TodayCards cards={cards} client={cardsClient} describe={describeVisit} userName={userName} onNavigate={onNavigate} />);
  });
  await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  return {onNavigate};
}

const sections = () => Array.from(container?.querySelectorAll<HTMLElement>('section.today-card') ?? []);
const section = (name: string) => sections().find(element => element.dataset.card === `platform.fieldservice:${name}`);
const headings = () => sections().map(element => element.querySelector('h2')?.textContent);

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
});
