// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, describe, expect, it, vi} from 'vitest';
import type {ObjectDescription, ObjectField, ObjectSummary} from '../objects/api';
import type {AppCardContribution} from '../shell/types';
import type {DashboardCardsClient} from './api';
import type {DashboardLayoutClient} from './layoutStore';
import {DashboardLayoutError} from './layoutStore';
import {TodayCards, type PersonalWidgetsManagement} from './TodayCards';
import {WidgetError, type PersonalWidget, type PersonalWidgetsClient} from './widgets';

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

const job = 'platform.fieldservice:job';
const appId = 'platform.fieldservice:jobs';
const uuid = (n: number) => `00000000-0000-4000-9000-${String(n).padStart(12, '0')}`;

function field(apiName: string, label: string, type: ObjectField['type'], extra: Partial<ObjectField> = {}): ObjectField {
  return {apiName, label, description: null, type, origin: 'plugin', required: false, unique: false, indexed: true, options: [], referenceObject: null, deleteBehaviour: null, trackHistory: false, version: 1, ...extra};
}

const jobSummary = {apiName: job, label: 'Job', pluralLabel: 'Jobs', description: null, origin: 'plugin', keyPrefix: 'job', nameLabel: 'Job', inNavigation: true, sharingModel: 'private', grantHierarchy: true} as ObjectSummary;
const jobDescription = {
  ...jobSummary, trackHistory: false, pathField: null, access: {read: true, create: true, edit: true, delete: false, view_all: false, modify_all: false}, version: 1,
  fields: [
    field('platform.fieldservice:status', 'Status', 'picklist', {options: [{value: 'unscheduled', label: 'Unscheduled', active: true, default: true}, {value: 'done', label: 'Done', active: true, default: false}]}),
    field('platform.fieldservice:client_name', 'Client', 'text'),
    field('platform.fieldservice:hours', 'Hours', 'number'),
  ],
} as unknown as ObjectDescription;

const unserved = (): DashboardLayoutClient => ({
  get: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
  put: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
  reset: vi.fn(async () => { throw new DashboardLayoutError('unserved'); }),
});

const cardsClient: DashboardCardsClient = {card: vi.fn(async () => ({presentation: 'count' as const, count: 3}))};

function widgetsClient(widgets: PersonalWidget[] = [], overrides: Partial<PersonalWidgetsClient> = {}) {
  return {
    list: vi.fn(async () => widgets),
    create: vi.fn(async (_app: string, input: Omit<PersonalWidget, 'id'>) => ({id: uuid(9), ...input})),
    update: vi.fn(async (_app: string, id: string, input: Omit<PersonalWidget, 'id'>) => ({id, ...input})),
    remove: vi.fn(async () => undefined),
    ...overrides,
  };
}

const plain = (value: string | null | undefined) => (value ?? '').replace(/[\u2068\u2069]/g, '');
const settle = () => act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
const sheet = () => document.querySelector<HTMLElement>('[role="dialog"]');
const button = (text: string, scope: ParentNode | null | undefined = document) => Array.from(scope?.querySelectorAll<HTMLButtonElement>('button') ?? []).find(element => plain(element.textContent) === text || plain(element.getAttribute('aria-label')) === text);
/** A control by its label; "Field of condition 2" finds Field within the group named Condition 2. */
const labelled = <T extends HTMLElement>(text: string): T | undefined => {
  const within = /^(Field|Comparison|Value) of condition (\d+)$/.exec(text);
  const scope: ParentNode | null | undefined = within
    ? Array.from(sheet()?.querySelectorAll('fieldset.widget-builder__condition') ?? []).find(group => plain(group.querySelector('legend')?.textContent) === `Condition ${within[2]}`)
    : sheet();
  const wanted = within ? within[1] : text;
  const label = Array.from(scope?.querySelectorAll('label') ?? []).find(element => plain(element.textContent) === wanted);
  const id = label?.getAttribute('for');
  return (id ? document.getElementById(id) : undefined) as T | undefined;
};
const choose = async (text: string, value: string) => {
  await act(async () => {
    const select = labelled<HTMLSelectElement>(text);
    if (select) select.value = value;
    select?.dispatchEvent(new Event('change', {bubbles: true}));
  });
  await settle();
};
const type = async (text: string, value: string) => {
  await act(async () => {
    const input = labelled<HTMLInputElement>(text);
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    if (input && setter) setter.call(input, value);
    input?.dispatchEvent(new Event('input', {bubbles: true}));
  });
};
const click = async (target: HTMLElement | undefined | null) => { await act(async () => { target?.click(); }); await settle(); };

async function mount(cards: AppCardContribution[], widgets: PersonalWidgetsManagement) {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(<TodayCards cards={cards} client={cardsClient} describe={vi.fn(async () => jobDescription)} userName={vi.fn(async () => undefined)} onNavigate={vi.fn()}
      layoutScope={{workspaceId: 'ws1', memberId: 'usr-ana', appId}} layouts={unserved()} widgets={widgets} />);
  });
  await settle();
}

async function openAddWidget() {
  await click(container?.querySelector<HTMLButtonElement>('.today-toolbar button'));
  await click(button('Add widget', container));
}

function management(client = widgetsClient()): PersonalWidgetsManagement & {client: ReturnType<typeof widgetsClient>; onChanged: ReturnType<typeof vi.fn>} {
  return {appId, client, objects: vi.fn(async () => [jobSummary]), onChanged: vi.fn()};
}

describe('making widgets of one\'s own (ADR 0048 §4)', () => {
  it('is offered to every member, even on an app with no cards', async () => {
    const widgets = management();
    await mount([], widgets);
    await openAddWidget();
    expect(plain(sheet()?.querySelector('.today-own-widgets h3')?.textContent)).toBe('Your widgets');
    expect(button('Make a widget', sheet())).toBeDefined();
  });

  it('builds a count of my records today compared with yesterday, keeps it and reads the cards again', async () => {
    const widgets = management();
    await mount([], widgets);
    await openAddWidget();
    await click(button('Make a widget', sheet()));
    // Nothing can be kept before an object is chosen.
    expect(button('Make widget', sheet())?.disabled).toBe(true);
    await choose('Records of', job);
    await click(button('Add a condition', sheet()));
    await choose('Field of condition 1', 'owner');
    expect(labelled<HTMLSelectElement>('Comparison of condition 1')?.value).toBe('me');
    await click(button('Add a condition', sheet()));
    await choose('Field of condition 2', 'created_at');
    expect(labelled<HTMLSelectElement>('Value of condition 2')?.value).toBe('TODAY');
    const compare = Array.from(sheet()?.querySelectorAll('label') ?? []).find(element => plain(element.textContent) === 'Compare with yesterday')?.querySelector('input');
    await click(compare);
    // A name is needed.
    await click(button('Make widget', sheet()));
    expect(plain(sheet()?.textContent)).toContain('Give the widget a name.');
    expect(widgets.client.create).not.toHaveBeenCalled();
    await type('Widget name', 'My jobs today');
    await click(button('Make widget', sheet()));
    expect(widgets.client.create).toHaveBeenCalledWith(appId, {
      kind: 'count', label: 'My jobs today',
      query: `SELECT COUNT() FROM ${job} WHERE owner = $me AND created_at = TODAY`,
      fields: [],
      compare: {query: `SELECT COUNT() FROM ${job} WHERE owner = $me AND created_at = YESTERDAY`, label: 'yesterday'},
    });
    expect(widgets.onChanged).toHaveBeenCalled();
    expect(sheet()?.querySelector('.widget-builder')).toBeNull();
    expect(plain(container?.querySelector('p.sr-only[role="status"]')?.textContent)).toBe('My jobs today made.');
  });

  it('builds a list with picklist values, fields to show and an order', async () => {
    const widgets = management();
    await mount([], widgets);
    await openAddWidget();
    await click(button('Make a widget', sheet()));
    await click(sheet()?.querySelector<HTMLInputElement>('input[type="radio"][value="list"]'));
    await choose('Records of', job);
    await click(button('Add a condition', sheet()));
    await choose('Field of condition 1', 'platform.fieldservice:status');
    // A picklist condition needs a value.
    expect(button('Make widget', sheet())?.disabled).toBe(true);
    const unscheduled = Array.from(sheet()?.querySelectorAll('label') ?? []).find(element => plain(element.textContent) === 'Unscheduled')?.querySelector('input');
    await click(unscheduled);
    await choose('Field 1 to show', 'platform.fieldservice:client_name');
    await choose('Order by', 'created_at');
    await choose('Direction', 'desc');
    await type('Widget name', 'Waiting');
    await click(button('Make widget', sheet()));
    expect(widgets.client.create).toHaveBeenCalledWith(appId, {
      kind: 'list', label: 'Waiting',
      query: `SELECT name, platform.fieldservice:client_name FROM ${job} WHERE platform.fieldservice:status IN ('unscheduled') ORDER BY created_at DESC`,
      fields: ['platform.fieldservice:client_name'], compare: null,
    });
  });

  it('says why a widget could not be kept, and stays open', async () => {
    const widgets = management(widgetsClient([], {create: vi.fn(async () => { throw new WidgetError('unusable'); })}));
    await mount([], widgets);
    await openAddWidget();
    await click(button('Make a widget', sheet()));
    await choose('Records of', job);
    await type('Widget name', 'All jobs');
    await click(button('Make widget', sheet()));
    expect(plain(sheet()?.querySelector('[role="alert"]')?.textContent)).toContain('You can\'t see everything this widget needs');
    expect(sheet()?.querySelector('.widget-builder')).not.toBeNull();
    expect(widgets.onChanged).not.toHaveBeenCalled();
  });

  it('reopens a widget it made, and saves the change in place', async () => {
    const mine: PersonalWidget = {id: uuid(1), kind: 'count', label: 'Mine', query: `SELECT COUNT() FROM ${job} WHERE owner = $me`, fields: [], compare: null};
    const widgets = management(widgetsClient([mine]));
    await mount([], widgets);
    await openAddWidget();
    expect(Array.from(sheet()?.querySelectorAll('.today-own-widgets .today-add__name') ?? []).map(element => element.textContent)).toEqual(['Mine']);
    await click(button('Edit Mine', sheet()));
    expect(labelled<HTMLSelectElement>('Records of')?.value).toBe(job);
    expect(labelled<HTMLSelectElement>('Comparison of condition 1')?.value).toBe('me');
    expect(labelled<HTMLInputElement>('Widget name')?.value).toBe('Mine');
    await choose('Comparison of condition 1', 'not_me');
    await click(button('Save widget', sheet()));
    expect(widgets.client.update).toHaveBeenCalledWith(appId, uuid(1), {kind: 'count', label: 'Mine', query: `SELECT COUNT() FROM ${job} WHERE owner != $me`, fields: [], compare: null});
  });

  it('shows a widget it did not write as text, to delete rather than change', async () => {
    const other: PersonalWidget = {id: uuid(2), kind: 'count', label: 'Either', query: `SELECT COUNT() FROM ${job} WHERE owner = $me OR created_at = TODAY`, fields: [], compare: null};
    const widgets = management(widgetsClient([other]));
    await mount([], widgets);
    await openAddWidget();
    await click(button('Edit Either', sheet()));
    expect(plain(sheet()?.textContent)).toContain('This widget can\'t be changed here');
    expect(sheet()?.querySelector('pre')?.textContent).toBe(other.query);
    expect(button('Save widget', sheet())).toBeUndefined();
  });

  it('shows each number condition\'s own value after an earlier one is removed', async () => {
    const widgets = management();
    await mount([], widgets);
    await openAddWidget();
    await click(button('Make a widget', sheet()));
    await choose('Records of', job);
    for (const [position, value] of [[1, '5'], [2, '7']] as const) {
      await click(button('Add a condition', sheet()));
      await choose(`Field of condition ${position}`, 'platform.fieldservice:hours');
      await choose(`Comparison of condition ${position}`, 'gt');
      await type(`Value of condition ${position}`, value);
    }
    await click(button('Remove condition 1', sheet()));
    expect(labelled<HTMLInputElement>('Value of condition 1')?.value).toBe('7');
    await type('Widget name', 'Long');
    await click(button('Make widget', sheet()));
    expect(vi.mocked(widgets.client.create).mock.calls[0]?.[1].query).toBe(`SELECT COUNT() FROM ${job} WHERE platform.fieldservice:hours > 7`);
  });

  it('asks the widget\'s answer again once a change to it is saved', async () => {
    const mine: PersonalWidget = {id: uuid(1), kind: 'count', label: 'Mine', query: `SELECT COUNT() FROM ${job} WHERE owner = $me`, fields: [], compare: null};
    const widgets = management(widgetsClient([mine]));
    vi.mocked(cardsClient.card).mockClear();
    await mount([{id: `@widget:${uuid(1)}`, plugin: 'platform.fieldservice', label: 'Mine', presentation: 'count', route: null, personal: true}], widgets);
    const asked = vi.mocked(cardsClient.card).mock.calls.length;
    expect(asked).toBeGreaterThan(0);
    await openAddWidget();
    await click(button('Edit Mine', sheet()));
    await choose('Comparison of condition 1', 'not_me');
    await click(button('Save widget', sheet()));
    expect(vi.mocked(cardsClient.card).mock.calls.length).toBeGreaterThan(asked);
  });

  it('deletes one of the member\'s widgets', async () => {
    const mine: PersonalWidget = {id: uuid(1), kind: 'count', label: 'Mine', query: `SELECT COUNT() FROM ${job}`, fields: [], compare: null};
    const widgets = management(widgetsClient([mine]));
    await mount([], widgets);
    await openAddWidget();
    await click(button('Delete Mine', sheet()));
    expect(widgets.client.remove).toHaveBeenCalledWith(appId, uuid(1));
    expect(widgets.onChanged).toHaveBeenCalled();
  });

  it('stops offering Make a widget at the most a member may make', async () => {
    const many = Array.from({length: 30}, (_, n): PersonalWidget => ({id: uuid(n + 1), kind: 'count', label: `W${n}`, query: `SELECT COUNT() FROM ${job}`, fields: [], compare: null}));
    await mount([], management(widgetsClient(many)));
    await openAddWidget();
    expect(button('Make a widget', sheet())).toBeUndefined();
    expect(plain(sheet()?.textContent)).toContain('You have 30 widgets on this app');
  });

  it('says a synced device keeps none of its own', async () => {
    await mount([], management(widgetsClient([], {list: vi.fn(async () => { throw new WidgetError('server_only'); })})));
    await openAddWidget();
    expect(plain(sheet()?.textContent)).toContain('not on a synced device');
    expect(button('Make a widget', sheet())).toBeUndefined();
  });
});

describe('a widget of one\'s own the member can no longer use (ADR 0048 §2)', () => {
  const unavailable: AppCardContribution = {id: `@widget:${uuid(1)}`, plugin: 'platform.fieldservice', label: 'Secret count', presentation: 'count', route: null, personal: true, available: false};

  it('says "You don\'t have access to this", asks nothing, and can be deleted', async () => {
    const widgets = management();
    vi.mocked(cardsClient.card).mockClear();
    await mount([unavailable], widgets);
    const shown = container?.querySelector<HTMLElement>(`[data-card="@widget:${uuid(1)}"]`);
    expect(plain(shown?.textContent)).toContain('You don\'t have access to this.');
    expect(cardsClient.card).not.toHaveBeenCalled();
    await click(button('Delete Secret count', shown));
    expect(widgets.client.remove).toHaveBeenCalledWith(appId, uuid(1));
    expect(widgets.onChanged).toHaveBeenCalled();
  });
});
