import {isLocalRoute} from '../shell/data';
import {describe, expect, it, vi} from 'vitest';
import {appCardsFromApi, appsFromApi} from '../shell/data';
import {cardBodyFromApi, createDashboardCardsApiClient, DashboardCardsError, MAX_CARD_RECORDS, MAX_REPORT_CARD_ROWS} from './api';

const record = (id: string, extra: Record<string, unknown> = {}) => ({id, name: `Visit ${id}`, route: `/o/platform.fieldservice:visit/${id}`, fields: [{key: 'platform.fieldservice:status', label: 'Status', value: 'scheduled'}], ...extra});

function respond(status: number, body: unknown) {
  return vi.fn<typeof fetch>(async () => new Response(typeof body === 'string' ? body : JSON.stringify(body), {status, headers: {'content-type': 'application/json'}}));
}

async function failure(promise: Promise<unknown>): Promise<string> {
  try {
    await promise;
  } catch (error) {
    return error instanceof DashboardCardsError ? error.reason : 'other';
  }
  return 'none';
}

describe('the cards an app offers (ADR 0041 §5)', () => {
  it('keeps each card the host offers, in its order, as inert data', () => {
    const cards = appCardsFromApi([
      {id: 'platform.fieldservice:todays_visits', plugin: 'platform.fieldservice', label: "Today's visits", description: 'Your visits today, in order', presentation: 'list', route: '/o/platform.fieldservice:visit?view=calendar'},
      {id: 'platform.fieldservice:next_visit', plugin: 'platform.fieldservice', label: 'Next visit', presentation: 'next', route: null},
    ]);
    expect(cards).toEqual([
      {id: 'platform.fieldservice:todays_visits', plugin: 'platform.fieldservice', label: "Today's visits", description: 'Your visits today, in order', presentation: 'list', route: '/o/platform.fieldservice:visit?view=calendar'},
      {id: 'platform.fieldservice:next_visit', plugin: 'platform.fieldservice', label: 'Next visit', presentation: 'next', route: null},
    ]);
  });

  it('drops cards of an unexpected shape or presentation, and repeats', () => {
    const good = {id: 'p.x:count', plugin: 'p.x', label: 'Count', presentation: 'count', route: null};
    expect(appCardsFromApi([
      good,
      {...good},
      {...good, id: 'p.x:chart', presentation: 'chart'},
      {...good, id: 'no-colon'},
      {...good, id: 'p.x:nolabel', label: ''},
      {...good, id: 'p.x:labelobject', label: {html: '<b>x</b>'}},
      null,
      'p.x:text',
    ]).map(card => card.id)).toEqual(['p.x:count']);
    expect(appCardsFromApi('cards')).toEqual([]);
    expect(appCardsFromApi(undefined)).toEqual([]);
  });

  it('treats a route that is not a path on this origin as none', () => {
    const base = {plugin: 'p.x', label: 'Card', presentation: 'count'};
    const routes = ['https://evil.example/', '//evil.example', 'javascript:alert(1)', '/\\evil', 42];
    expect(appCardsFromApi(routes.map((route, index) => ({...base, id: `p.x:c${index}`, route}))).map(card => card.route)).toEqual(routes.map(() => null));
  });

  it('keeps the plugin\'s eight cards and the workspace\'s ten, and no more', () => {
    const cards = Array.from({length: 20}, (_, index) => ({id: `p.x:c${index}`, plugin: 'p.x', label: `Card ${index}`, presentation: 'count', route: null}));
    expect(appCardsFromApi(cards)).toHaveLength(18);
  });

  it('carries the cards on the app, and none when it lists none', () => {
    const item = {id: 'objects.p.x:job', kind: 'object', label: 'Jobs', route: '/o/p.x:job', object: 'p.x:job'};
    const [withCards, without] = appsFromApi([
      {id: 'p.x:jobs', label: 'Jobs', icon: 'jobs', items: [item], cards: [{id: 'p.x:done', plugin: 'p.x', label: 'Done today', presentation: 'count', route: null}]},
      {id: 'p.x:other', label: 'Other', icon: 'jobs', items: [item], cards: []},
    ]);
    expect(withCards?.cards?.map(card => card.id)).toEqual(['p.x:done']);
    expect(without && 'cards' in without).toBe(false);
  });
});

describe('a card\'s answer (ADR 0041 §5)', () => {
  it('reads each presentation', () => {
    expect(cardBodyFromApi({presentation: 'count', count: 3}, 'count')).toEqual({presentation: 'count', count: 3});
    expect(cardBodyFromApi({presentation: 'next', record: null}, 'next')).toEqual({presentation: 'next', record: null});
    const address = {line1: 'Rua Augusta 100', locality: 'Lisboa', country: 'PT'};
    expect(cardBodyFromApi({presentation: 'next', record: record('vis1', {address})}, 'next')).toEqual({presentation: 'next', record: {...record('vis1'), address}});
    expect(cardBodyFromApi({presentation: 'list', records: [record('vis1'), record('vis2')]}, 'list')).toMatchObject({presentation: 'list', records: [{id: 'vis1', name: 'Visit vis1'}, {id: 'vis2'}]});
    expect(cardBodyFromApi({
      presentation: 'report',
      report: {id: 'rep1', name: 'Open pipeline by stage', chart: 'bar', label_column: 'platform.sales:stage', value_column: 'amount'},
      columns: [{key: 'platform.sales:stage', type: 'picklist'}, {key: 'amount', type: 'number'}],
      rows: [{'platform.sales:stage': 'proposal', amount: 12000}],
    }, 'report')).toEqual({
      presentation: 'report',
      report: {id: 'rep1', name: 'Open pipeline by stage', chart: 'bar', labelColumn: 'platform.sales:stage', valueColumn: 'amount'},
      columns: [{key: 'platform.sales:stage', type: 'picklist'}, {key: 'amount', type: 'number'}],
      rows: [{'platform.sales:stage': 'proposal', amount: 12000}],
    });
  });

  it('cuts lists, fields and rows to their limits', () => {
    const many = Array.from({length: 14}, (_, index) => record(`vis${index}`, {fields: Array.from({length: 5}, (__, field) => ({key: `f${field}`, label: `F${field}`, value: field}))}));
    const list = cardBodyFromApi({presentation: 'list', records: many}, 'list');
    expect(list.presentation === 'list' && list.records).toHaveLength(MAX_CARD_RECORDS);
    expect(list.presentation === 'list' && list.records[0]?.fields).toHaveLength(3);
    const rows = Array.from({length: 80}, (_, index) => ({n: index}));
    const report = cardBodyFromApi({presentation: 'report', report: {id: 'r', name: 'R', chart: 'table'}, columns: [{key: 'n', type: 'number'}], rows}, 'report');
    expect(report.presentation === 'report' && report.rows).toHaveLength(MAX_REPORT_CARD_ROWS);
  });

  it('reads names that are not text, and record routes off this origin as none', () => {
    const body = cardBodyFromApi({presentation: 'list', records: [record('a', {name: null}), record('b', {name: 42}), record('c', {route: 'https://evil.example/x'})]}, 'list');
    expect(body.presentation === 'list' && body.records.map(item => [item.name, item.route])).toEqual([['', '/o/platform.fieldservice:visit/a'], ['42', '/o/platform.fieldservice:visit/b'], ['Visit c', null]]);
  });

  it('reads a count card\'s comparison, and drops one of another shape without failing the count', () => {
    expect(cardBodyFromApi({presentation: 'count', count: 5, compare: {label: ' yesterday ', count: 2}}, 'count')).toEqual({presentation: 'count', count: 5, compare: {label: 'yesterday', count: 2}});
    for (const compare of [null, 'yesterday', {label: 'yesterday'}, {label: 'yesterday', count: '2'}, {label: 'yesterday', count: Number.POSITIVE_INFINITY}, {label: '', count: 2}, {label: '   ', count: 2}, {label: 'y'.repeat(41), count: 2}, {label: 'a\u0007b', count: 2}, {label: 7, count: 2}, [2]]) {
      expect(cardBodyFromApi({presentation: 'count', count: 5, compare}, 'count'), JSON.stringify(compare)).toEqual({presentation: 'count', count: 5});
    }
    // A comparison label is text, never markup.
    expect(cardBodyFromApi({presentation: 'count', count: 1, compare: {label: '<img src=x onerror=alert(1)>', count: 0}}, 'count')).toMatchObject({compare: {label: '<img src=x onerror=alert(1)>'}});
  });

  it('refuses an answer of another shape or presentation', () => {
    const invalid = (body: unknown, presentation: 'list' | 'count' | 'next' | 'report') => {
      try {
        cardBodyFromApi(body, presentation);
      } catch (error) {
        return error instanceof DashboardCardsError && error.reason === 'invalid';
      }
      return false;
    };
    expect(invalid(null, 'count')).toBe(true);
    expect(invalid({presentation: 'count', count: '3'}, 'count')).toBe(true);
    expect(invalid({presentation: 'count', count: Number.NaN}, 'count')).toBe(true);
    expect(invalid({presentation: 'list', count: 3}, 'count')).toBe(true);
    expect(invalid({presentation: 'list', records: 'none'}, 'list')).toBe(true);
    expect(invalid({presentation: 'list', records: [{name: 'no id'}]}, 'list')).toBe(true);
    expect(invalid({presentation: 'next'}, 'next')).toBe(true);
    expect(invalid({presentation: 'report', report: {id: 'r', name: 'R'}, rows: []}, 'report')).toBe(true);
  });
});

describe('the card client', () => {
  it('asks for one card of the workspace, uncached, and reads its answer', async () => {
    const fetcher = respond(200, {id: 'platform.fieldservice:done_today', presentation: 'count', count: 4});
    const client = createDashboardCardsApiClient('ws 1', fetcher);
    await expect(client.card('platform.fieldservice:done_today', 'count')).resolves.toEqual({presentation: 'count', count: 4});
    const [url, init] = fetcher.mock.calls[0] ?? [];
    expect(url).toBe('/api/v1/workspaces/ws%201/dashboard-cards/platform.fieldservice%3Adone_today');
    expect(init).toMatchObject({credentials: 'same-origin', cache: 'no-store'});
  });

  it('says a card the member cannot use is missing, and tells other failures apart', async () => {
    expect(await failure(createDashboardCardsApiClient('ws', respond(404, {code: 'resource.unavailable'})).card('p.x:y', 'count'))).toBe('missing');
    expect(await failure(createDashboardCardsApiClient('ws', respond(500, {})).card('p.x:y', 'count'))).toBe('unavailable');
    expect(await failure(createDashboardCardsApiClient('ws', respond(200, 'not json')).card('p.x:y', 'count'))).toBe('invalid');
    expect(await failure(createDashboardCardsApiClient('ws', respond(200, {presentation: 'count'})).card('p.x:y', 'count'))).toBe('invalid');
    const offline = vi.fn<typeof fetch>(async () => { throw new TypeError('offline'); });
    expect(await failure(createDashboardCardsApiClient('ws', offline).card('p.x:y', 'count'))).toBe('unavailable');
  });
});

describe('in-app routes from plugins and answers', () => {
  it('stay one path on this origin, whatever a browser would strip from them', () => {
    for (const route of ['/o/platform.fieldservice:visit', '/o/x?view=calendar', '/reports/r1']) expect(isLocalRoute(route)).toBe(true);
    // Browsers drop tabs and newlines from URLs, so these would become "//evil.example".
    for (const route of ['/\t/evil.example', '/\n/evil.example', '/\r/evil.example', '//evil.example', '/\\evil.example', 'javascript:alert(1)', 'https://evil.example', '/ /evil.example', '/\u0000x', '/ /x']) {
      expect(isLocalRoute(route), JSON.stringify(route)).toBe(false);
    }
  });
});
