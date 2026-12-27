import {ObjectsApiError} from '../objects/api';
import {isLocalRoute} from '../shell/data';
import {describe, expect, it, vi} from 'vitest';
import {appCardsFromApi, appsFromApi} from '../shell/data';
import {cardBodyFromApi, createDashboardCardsApiClient, createWorkspaceCardsApiClient, DashboardCardsError, MAX_CARD_RECORDS, MAX_REPORT_CARD_ROWS, WorkspaceCardError} from './api';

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

  it('keeps the plugin\'s eight cards, the workspace\'s ten and the member\'s own thirty, and no more', () => {
    const cards = Array.from({length: 50}, (_, index) => ({id: `p.x:c${index}`, plugin: 'p.x', label: `Card ${index}`, presentation: 'count', route: null}));
    expect(appCardsFromApi(cards)).toHaveLength(48);
  });

  it('keeps the member\'s own widgets after a full app\'s plugin and workspace cards', () => {
    const plugin = Array.from({length: 8}, (_, index) => ({id: `p.x:c${index}`, plugin: 'p.x', label: `Card ${index}`, presentation: 'count', route: null}));
    const workspace = Array.from({length: 10}, (_, index) => ({id: `@report:018f0000-0000-7000-8000-${String(index).padStart(12, '0')}`, plugin: 'p.x', label: `Report ${index}`, presentation: 'report', route: null, workspace: true}));
    const own = Array.from({length: 30}, (_, index) => ({id: `@widget:018f0000-0000-7000-9000-${String(index).padStart(12, '0')}`, plugin: 'p.x', label: `Mine ${index}`, presentation: 'count', route: null, personal: true}));
    const kept = appCardsFromApi([...plugin, ...workspace, ...own]).map(card => card.id);
    expect(kept).toHaveLength(48);
    expect(kept.slice(18)).toEqual(own.map(card => card.id));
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
  it('reads the way to a next record, and leaves out one that names no action or field', () => {
    const read = (journey: unknown) => {
      const body = cardBodyFromApi({presentation: 'next', record: record('vis1', {version: 3}), journey}, 'next');
      return body.presentation === 'next' ? body.journey : undefined;
    };
    const undo = {name: 'not_going', label: 'Not going', fields: [], confirm: true};
    expect(read({object: 'o', action: 'on_my_way', address: 'address', to: {line1: 'Rua 1'}, message: true, undo})).toEqual({object: 'o', action: 'on_my_way', address: 'address', to: {line1: 'Rua 1'}, message: true, undo});
    expect(read({object: 'o', action: 'on_my_way', address: 'address'})).toEqual({object: 'o', action: 'on_my_way', address: 'address', message: false});
    expect(read({object: 'o', action: 'on_my_way'})).toBeUndefined();
    expect(read(undefined)).toBeUndefined();
  });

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

describe('reports added for everyone (ADR 0041 §5)', () => {
  const report = '00000000-0000-4000-8000-000000000001';
  const card = (id: string, extra: Record<string, unknown> = {}) => ({id, plugin: 'platform.reports', label: 'Overdue', presentation: 'report', route: `/reports/${report}`, ...extra});

  it('marks a card the workspace added, and only one whose id names a report', () => {
    const cards = appCardsFromApi([
      card(`@report:${report}`, {workspace: true}),
      card('platform.fieldservice:pipeline', {workspace: true}),
      card('@report:not-a-uuid', {workspace: true}),
      card(`@report:${report.replace('1', '2')}`, {workspace: 'yes'}),
    ]);
    expect(cards.map(item => [item.id, item.workspace ?? false])).toEqual([
      [`@report:${report}`, true],
      ['platform.fieldservice:pipeline', false],
      ['@report:not-a-uuid', false],
      [`@report:${report.replace('1', '2')}`, false],
    ]);
  });

  it('adds and removes through the app\'s card routes, with the ids encoded', async () => {
    const fetcher = respond(201, {});
    const client = createWorkspaceCardsApiClient('ws 1', fetcher);
    await client.add('platform.fieldservice:jobs', report);
    const [addUrl, addInit] = fetcher.mock.calls[0] ?? [];
    expect(addUrl).toBe('/api/v1/workspaces/ws%201/apps/platform.fieldservice%3Ajobs/cards');
    expect(addInit?.method).toBe('POST');
    expect(addInit?.credentials).toBe('same-origin');
    expect(JSON.parse(String(addInit?.body))).toEqual({report_id: report});
    const removing = vi.fn<typeof fetch>(async () => new Response(null, {status: 204}));
    await createWorkspaceCardsApiClient('ws', removing).remove('a:b', '../x');
    expect(removing.mock.calls[0]?.[0]).toBe('/api/v1/workspaces/ws/apps/a%3Ab/cards/..%2Fx');
    expect(removing.mock.calls[0]?.[1]?.method).toBe('DELETE');
  });

  it('names each failure by its stable code', async () => {
    const reason = async (status: number, body: unknown) => {
      try {
        await createWorkspaceCardsApiClient('ws', respond(status, body)).add('a:b', report);
      } catch (error) {
        return error instanceof WorkspaceCardError ? error.reason : 'other';
      }
      return 'none';
    };
    expect(await reason(409, {code: 'apps.card_exists'})).toBe('exists');
    expect(await reason(409, {code: 'apps.cards_limit_reached'})).toBe('limit');
    expect(await reason(409, {code: 'records.version_conflict'})).toBe('unavailable');
    expect(await reason(400, {code: 'validation.failed', errors: [{field: 'report_id', code: 'apps.card_report_private', detail: ''}]})).toBe('private');
    expect(await reason(400, {code: 'validation.failed', errors: []})).toBe('unavailable');
    expect(await reason(404, {code: 'resource.unavailable'})).toBe('missing');
    expect(await reason(403, 'not json')).toBe('denied');
    expect(await reason(500, {})).toBe('unavailable');
    const offline = vi.fn<typeof fetch>(async () => { throw new TypeError('offline'); });
    await expect(createWorkspaceCardsApiClient('ws', offline).remove('a:b', report)).rejects.toMatchObject({reason: 'unavailable'});
  });
});

describe('a next card\'s quick actions and checklist (ADR 0041 §8)', () => {
  const actions = [
    {name: 'on_my_way', label: 'On my way', fields: []},
    {name: 'done', label: 'Done', fields: [{key: 'platform.fieldservice:completion_notes', label: 'Completion notes', type: 'long_text'}]},
  ];
  const checklist = {object: 'platform.fieldservice:checklist_item', done: 'platform.fieldservice:done', items: [
    {id: 'chk1', name: 'Close the stopcock', done: false, required: true, version: 2, editable: true},
    {id: 'chk2', name: 7, done: true, version: 1},
    {id: '', name: 'No id', done: false, version: 1},
  ]};

  it('keeps the fields shown through the record\'s lookup, at most three, dropping malformed ones', () => {
    const through = [
      {key: 'platform.fieldservice:client_name', label: 'Client name', type: 'text', value: 'João'},
      {key: 'platform.fieldservice:instructions', label: 'Instructions', type: 'long_text', value: '<b>Key</b>'},
      {key: '', label: 'Broken', type: 'text', value: 'x'},
      {key: 'a', label: 'A', type: 'text', value: 1},
      {key: 'b', label: 'B', type: 'text', value: 2},
    ];
    const body = cardBodyFromApi({presentation: 'next', record: {...record('vis1', {version: 3}), through}}, 'next');
    expect(body.presentation === 'next' ? body.record?.through : undefined).toEqual([through[0], through[1], through[3]]);
  });

  it('keeps the record\'s version, its actions and its checklist, as inert data', () => {
    const body = cardBodyFromApi({presentation: 'next', record: record('vis1', {version: 3}), actions, checklist}, 'next');
    expect(body).toEqual({presentation: 'next', record: {...record('vis1'), version: 3}, actions, checklist: {...checklist, items: [
      {id: 'chk1', name: 'Close the stopcock', done: false, required: true, version: 2, editable: true},
      {id: 'chk2', name: '7', done: true, required: false, version: 1, editable: false},
    ]}});
  });

  it('offers no action without the version, nor one of another shape, and at most three', () => {
    const called = (call: unknown) => { const read = cardBodyFromApi({presentation: 'next', record: record('vis1', {call})}, 'next'); return read.presentation === 'next' ? read.record?.call : undefined; };
    const whose = {number: '+351912345678', name: 'Maria Silva'};
    expect([called(whose), called({number: '+351912345678', name: 7}), called({number: 912345678}), called('+351912345678')]).toEqual([whose, {number: '+351912345678'}, undefined, undefined]);
    const unversioned = cardBodyFromApi({presentation: 'next', record: record('vis1'), actions}, 'next');
    expect(unversioned).toEqual({presentation: 'next', record: record('vis1')});
    const odd = cardBodyFromApi({presentation: 'next', record: record('vis1', {version: 1}), actions: [
      {name: 'a', label: '', fields: []},
      {name: 'b', label: 'B', fields: [{key: 'x', label: 'X'}]},
      {name: 'c', label: 'C'},
      ...['d', 'e', 'f', 'g'].map(name => ({name, label: name.toUpperCase(), fields: []})),
    ]}, 'next');
    expect(odd.presentation === 'next' && odd.actions?.map(action => action.name)).toEqual(['c', 'd', 'e']);
  });

  it('runs an action and ticks an item through the record routes, with the ids encoded', async () => {
    const fetcher = respond(200, {id: 'vis1'});
    const client = createDashboardCardsApiClient('ws 1', fetcher);
    await client.runAction?.('platform.fieldservice:visit', 'vis/1', 'on_my_way', 3, {});
    const [url, init] = fetcher.mock.calls[0] ?? [];
    expect(url).toBe('/api/v1/workspaces/ws%201/objects/platform.fieldservice%3Avisit/records/vis%2F1/quick-actions/on_my_way');
    expect(init?.method).toBe('POST');
    expect(init?.credentials).toBe('same-origin');
    expect(JSON.parse(String(init?.body))).toEqual({expected_version: 3, values: {}});
    await client.tick?.('platform.fieldservice:checklist_item', 'chk1', 'platform.fieldservice:done', true, 2);
    const [tickUrl, tickInit] = fetcher.mock.calls[1] ?? [];
    expect(tickUrl).toBe('/api/v1/workspaces/ws%201/objects/platform.fieldservice%3Achecklist_item/records/chk1');
    expect(tickInit?.method).toBe('PATCH');
    expect(JSON.parse(String(tickInit?.body))).toEqual({'platform.fieldservice:done': true, expected_version: 2});
  });

  it('does not take a success that is not the record for saved', async () => {
    const page = vi.fn<typeof fetch>(async () => new Response('<!doctype html>', {status: 200}));
    for (const fetcher of [page, respond(200, {}), respond(200, null)]) await expect(createDashboardCardsApiClient('ws', fetcher).runAction?.('a:b', 'r', 'done', 1, {})).rejects.toMatchObject({reason: 'unavailable'});
  });

  it('waits 30 seconds for a write or a message, then answers that it could not, and ends the request', async () => {
    vi.useFakeTimers();
    try {
      const signals: (AbortSignal | null | undefined)[] = [];
      const client = createDashboardCardsApiClient('ws', vi.fn<typeof fetch>((_url, init) => { signals.push(init?.signal); return new Promise<Response>(() => undefined); }));
      const ended: unknown[] = [];
      for (const work of [client.runAction?.('a:b', 'r', 'done', 1, {}), client.tick?.('a:b', 'r', 'a:done', true, 1), client.prepareMessage?.('a:b', 'r', 'go', 'en')]) work?.catch((error: unknown) => { ended.push(error); });
      await vi.advanceTimersByTimeAsync(29_000);
      expect(ended).toEqual([]);
      await vi.advanceTimersByTimeAsync(1_500);
      expect(ended).toHaveLength(3);
      for (const error of ended) expect(error).toMatchObject({reason: 'unavailable'});
      expect(signals.map(signal => signal?.aborted)).toEqual([true, true, true]);
    } finally {
      vi.useRealTimers();
    }
  });

  it('answers a refusal as the objects API does, with its code and issues', async () => {
    const issue = {field: 'platform.fieldservice:status', code: 'records.validation_rule', detail: 'Tick every required item.'};
    const refused = async (status: number, body: unknown) => {
      try {
        await createDashboardCardsApiClient('ws', respond(status, body)).runAction?.('a:b', 'r', 'done', 1, {});
      } catch (error) {
        return error;
      }
      return undefined;
    };
    expect(await refused(400, {code: 'validation.failed', errors: [issue]})).toMatchObject({reason: 'invalid', issues: [issue]});
    expect(await refused(409, {code: 'quick_actions.not_offered'})).toMatchObject({reason: 'conflict', code: 'quick_actions.not_offered'});
    expect(await refused(403, {code: 'permission.denied'})).toMatchObject({reason: 'denied'});
    const offline = vi.fn<typeof fetch>(async () => { throw new TypeError('offline'); });
    await expect(createDashboardCardsApiClient('ws', offline).tick?.('a:b', 'r', 'a:done', true, 1)).rejects.toMatchObject({reason: 'unavailable'});
  });

describe('the message an action prepares (ADR 0041 §9)', () => {
  const answer = (status: number, body: unknown) => vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) => new Response(JSON.stringify(body), {status, headers: {'content-type': 'application/json'}}));

  it('is read from the record\'s action, in the member\'s language', async () => {
    const fetcher = answer(200, {status: 'ready', to: '+351912345678', body: 'Olá Maria'});
    const prepared = await createDashboardCardsApiClient('ws 1', fetcher).prepareMessage?.('platform.fieldservice:visit', 'vis/1', 'on_my_way', 'pt-PT');
    expect(prepared).toEqual({status: 'ready', to: '+351912345678', body: 'Olá Maria'});
    const [url, init] = fetcher.mock.calls[0] ?? [];
    expect(url).toBe('/api/v1/workspaces/ws%201/objects/platform.fieldservice%3Avisit/records/vis%2F1/quick-actions/on_my_way/message?locale=pt-PT');
    expect(init?.method).toBeUndefined();
    expect(init?.body).toBeUndefined();
  });

  it('is no message when there is no number, or the answer is not a number and a text', async () => {
    expect(await createDashboardCardsApiClient('ws', answer(200, {status: 'no_number'})).prepareMessage?.('o', 'r', 'a', 'en')).toEqual({status: 'no_number'});
    expect(await createDashboardCardsApiClient('ws', answer(200, {status: 'not_here'})).prepareMessage?.('o', 'r', 'a', 'en')).toEqual({status: 'not_here'});
    expect(await createDashboardCardsApiClient('ws', answer(200, {status: 'unprepared'})).prepareMessage?.('o', 'r', 'a', 'en')).toEqual({status: 'unprepared'});
    // An answer that is not of the documented shape is an error, never "no number".
    await expect(createDashboardCardsApiClient('ws', answer(200, {status: 'ready', to: '+351 912;x', body: 'Hi'})).prepareMessage?.('o', 'r', 'a', 'en')).rejects.toBeInstanceOf(ObjectsApiError);
    await expect(createDashboardCardsApiClient('ws', answer(200, {})).prepareMessage?.('o', 'r', 'a', 'en')).rejects.toBeInstanceOf(ObjectsApiError);
    await expect(createDashboardCardsApiClient('ws', answer(404, {code: 'resource.not_found'})).prepareMessage?.('o', 'r', 'a', 'en')).rejects.toBeInstanceOf(Error);
  });

  it('marks the card actions that prepare one', () => {
    const body = cardBodyFromApi({presentation: 'next', record: {id: 'vis1', name: 'Visit', version: 1}, actions: [{name: 'on_my_way', label: 'On my way', fields: [], message: true}, {name: 'start', label: 'Start', fields: [], message: 'yes'}]}, 'next');
    expect(body.presentation === 'next' && body.actions).toEqual([{name: 'on_my_way', label: 'On my way', fields: [], message: true}, {name: 'start', label: 'Start', fields: []}]);
  });
});
});
