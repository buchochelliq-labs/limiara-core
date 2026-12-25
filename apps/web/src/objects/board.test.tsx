// @vitest-environment happy-dom
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {sourceText} from '../i18n';
import {createFixtureObjectsClient, ObjectsApiError, type ObjectDescription, type ObjectRecord, type ObjectsClient} from './api';
import {ObjectHome} from './ObjectPages';
import {BOARD_PAGE, boardColumns, boardFieldOf, RecordBoard} from './RecordBoard';
import {canMoveCards, columnTotal, moveTargets, movesThroughForm, placeCard, type BoardColumns} from './boardModel';
import {beginPress, edgeSpeed, EDGE_MAX_SPEED, holdPress, LONG_PRESS_MS, movePress, pageOf} from './boardGesture';
import {BoardUndoToast, UNDO_MS} from './BoardUndoToast';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
beforeEach(() => {
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  window.localStorage.clear();
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const settle = () => act(async () => { for (let i = 0; i < 3; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
/** Text as read, without the isolates that keep names from reordering a sentence. */
const plain = (value: string | null | undefined) => (value ?? '').replace(/[\u2068\u2069]/g, '');
const text = () => plain(container.textContent);
const column = (label: string) => [...container.querySelectorAll<HTMLElement>('.record-board__column')].find(item => item.querySelector('h3')?.textContent?.startsWith(label));
const cards = (label: string) => [...(column(label)?.querySelectorAll('.record-board__card .record-board__open') ?? [])].map(item => item.textContent);
const card = (name: string) => [...container.querySelectorAll<HTMLElement>('.record-board__card')].find(element => element.querySelector('.record-board__open')?.textContent === name);
const button = (name: string) => [...container.querySelectorAll('button')].find(item => plain(item.textContent).trim() === name || plain(item.getAttribute('aria-label')) === name);
const click = async (target: Element | undefined) => {
  expect(target).toBeDefined();
  await act(async () => { (target as HTMLElement).click(); });
  await settle();
};

/** The fixture's Projects, with a pipeline of stages: two open, one retired, and won and lost. */
function pipelineClient(change: (object: ObjectDescription) => ObjectDescription = object => object): ObjectsClient {
  const client = createFixtureObjectsClient();
  const describe = client.describe.bind(client);
  return {
    ...client,
    async describe(apiName, signal) {
      const object = await describe(apiName, signal);
      return change({...object, fields: object.fields.map(field => field.apiName !== 'custom:status' ? field : {...field, options: [
        {value: 'open', label: 'Open', active: true, default: true, outcome: 'open', weight: 20},
        {value: 'quoted', label: 'Quoted', active: true, default: false, outcome: 'open', weight: 50},
        {value: 'retired', label: 'Retired', active: false, default: false, outcome: 'open', weight: 30},
        {value: 'won', label: 'Won', active: true, default: false, outcome: 'positive', weight: 100},
        {value: 'lost', label: 'Lost', active: true, default: false, outcome: 'negative', weight: 0},
      ]})});
    },
  };
}

async function board(client: ObjectsClient, onOpen = vi.fn()) {
  const object = await client.describe('custom:project');
  const field = boardFieldOf(object)!;
  await act(async () => { root.render(<RecordBoard client={client} object={object} field={field} onOpen={onOpen} />); });
  await settle();
  return {object, field, onOpen};
}

async function moveWithMenu(name: string, stage: string) {
  await click(button(`Move ${name}`));
  const list = card(name)?.querySelector('.record-board__move-list');
  await click([...(list?.querySelectorAll('button') ?? [])].find(item => item.textContent === stage));
}

async function showClosed() {
  const toggle = container.querySelector('.record-board__toolbar input') as HTMLInputElement;
  await act(async () => { toggle.click(); });
  await settle();
}

describe('the board model (ADR 0037 §3)', () => {
  it('derives columns from the path field\'s metadata: active open values, closed ones on request, never inactive ones', async () => {
    const client = pipelineClient();
    const object = await client.describe('custom:project');
    const field = boardFieldOf(object)!;
    expect(field.apiName).toBe('custom:status');
    expect(boardFieldOf({...object, pathField: null})?.apiName).toBe('custom:status');
    expect(boardFieldOf({...object, pathField: null, fields: object.fields.filter(item => item.type !== 'picklist')})).toBeUndefined();
    expect(boardColumns(field, false).map(option => option.value)).toEqual(['open', 'quoted']);
    expect(boardColumns(field, true).map(option => option.value)).toEqual(['open', 'quoted', 'won', 'lost']);
  });

  it('offers every other active value as a target, closing ones last and through the form', async () => {
    const field = boardFieldOf(await pipelineClient().describe('custom:project'))!;
    const targets = moveTargets(field, 'open');
    expect(targets.open.map(option => option.value)).toEqual(['quoted']);
    expect(targets.closing.map(option => option.value)).toEqual(['won', 'lost']);
    expect(movesThroughForm(targets.open[0])).toBe(false);
    expect(movesThroughForm(targets.closing[0])).toBe(true);
  });

  it('lets only members who may edit the object and the field move cards', async () => {
    const object = await pipelineClient().describe('custom:project');
    const field = boardFieldOf(object)!;
    expect(canMoveCards(object, field)).toBe(true);
    expect(canMoveCards({...object, access: {...object.access, edit: false}}, field)).toBe(false);
    expect(canMoveCards(object, {...field, access: {read: true, edit: false}})).toBe(false);
  });

  it('moves a card between columns and puts it back where it was, and totals a column', () => {
    const record = (id: string, budget?: number) => ({id, name: id, values: budget === undefined ? {} : {'custom:budget': budget}}) as unknown as ObjectRecord;
    const columns: BoardColumns = {
      a: {records: [record('1', 100), record('2', 250.5), record('3')], next: null, status: 'ready', more: false},
      b: {records: [record('4')], next: null, status: 'ready', more: false},
    };
    const moved = placeCard(columns, record('2'), 'a', 'b');
    expect(moved.fromIndex).toBe(1);
    expect(moved.columns.a?.records.map(item => item.id)).toEqual(['1', '3']);
    expect(moved.columns.b?.records.map(item => item.id)).toEqual(['2', '4']);
    const back = placeCard(moved.columns, record('2'), 'b', 'a', moved.fromIndex);
    expect(back.columns.a?.records.map(item => item.id)).toEqual(['1', '2', '3']);
    // A hidden column simply does not show the card.
    expect(placeCard(columns, record('1'), 'a', 'hidden').columns.hidden).toBeUndefined();
    const budget = {apiName: 'custom:budget', type: 'currency'} as never;
    expect(columnTotal(columns.a?.records ?? [], budget)).toBe(350.5);
    expect(columnTotal(columns.b?.records ?? [], budget)).toBeNull();
  });
});

describe('the drag gesture', () => {
  it('drags with a mouse once it moves a little, so a click stays a click', () => {
    const press = beginPress('mouse', 100, 100);
    expect(movePress(press, 102, 101).phase).toBe('pressing');
    expect(movePress(press, 106, 100)).toMatchObject({phase: 'dragging', x: 106, y: 100});
  });

  it('lifts a card under a finger only after a long press; moving first is a scroll', () => {
    const press = beginPress('touch', 100, 100);
    // A finger that moves before the long press scrolls the columns, and the card ignores it from then on.
    const scrolled = movePress(press, 130, 102);
    expect(scrolled.phase).toBe('released');
    expect(holdPress(scrolled).phase).toBe('released');
    // A small tremble is still a press.
    const resting = movePress(press, 103, 102);
    expect(resting.phase).toBe('pressing');
    const lifted = holdPress(resting);
    expect(lifted).toMatchObject({phase: 'dragging', x: 100, y: 100});
    expect(movePress(lifted, 300, 120)).toMatchObject({phase: 'dragging', x: 300, y: 120});
    expect(LONG_PRESS_MS).toBeGreaterThanOrEqual(300);
    expect(LONG_PRESS_MS).toBeLessThanOrEqual(500);
  });

  it('scrolls the columns near their edges, faster nearer the edge', () => {
    expect(edgeSpeed(200, 0, 400)).toBe(0);
    expect(edgeSpeed(390, 0, 400)).toBeGreaterThan(0);
    expect(edgeSpeed(399, 0, 400)).toBeGreaterThan(edgeSpeed(360, 0, 400));
    expect(edgeSpeed(0, 0, 400)).toBe(-EDGE_MAX_SPEED);
    expect(pageOf(0, 1200, 400, 3)).toBe(0);
    expect(pageOf(400, 1200, 400, 3)).toBe(1);
    expect(pageOf(800, 1200, 400, 3)).toBe(2);
  });
});

describe('the board view (ADR 0037 §3)', () => {
  it('loads each column through the equality filter and shows closed ones on request', async () => {
    const client = pipelineClient();
    const list = vi.spyOn(client, 'listRecords');
    await board(client);
    expect(list).toHaveBeenCalledWith('custom:project', expect.objectContaining({filters: {'custom:status': 'open'}, limit: BOARD_PAGE}), expect.anything());
    expect(cards('Open')).toEqual(['Apollo']);
    expect(column('Retired')).toBeUndefined();
    expect(column('Won')).toBeUndefined();
    await showClosed();
    expect(cards('Won')).toEqual(['Gemini']);
    expect(column('Retired')).toBeUndefined();
    // A count, and the total of the currency field over the cards loaded.
    expect(column('Open')?.querySelector('.record-board__count')?.textContent).toBe('1');
    expect(column('Open')?.querySelector('.record-board__total')?.textContent).toContain('1,250.50');
  });

  it('moves a card with its version through Move, announces it and offers Undo', async () => {
    const client = pipelineClient();
    await board(client);
    const update = vi.spyOn(client, 'updateRecord');
    await moveWithMenu('Apollo', 'Quoted');
    expect(update).toHaveBeenCalledWith('custom:project', '0000000000000001', 1, {'custom:status': 'quoted'});
    expect(cards('Open')).toEqual([]);
    expect(cards('Quoted')).toEqual(['Apollo']);
    expect(plain(container.querySelector('[aria-live]')?.textContent)).toBe('Apollo moved to Quoted. Undo is offered for a few seconds at the bottom of the screen.');
    expect(plain(container.querySelector('.record-board__toast')?.textContent)).toContain('“Apollo” moved to Quoted');
    // Undo saves the previous value the same way, with the version the move returned.
    await click(button('Undo'));
    expect(update).toHaveBeenLastCalledWith('custom:project', '0000000000000001', 2, {'custom:status': 'open'});
    expect(cards('Open')).toEqual(['Apollo']);
    expect(cards('Quoted')).toEqual([]);
    expect(container.querySelector('.record-board__toast')).toBeNull();
    expect(plain(container.querySelector('[aria-live]')?.textContent)).toBe('Move undone. Apollo is back in Open.');
  });

  it('opens and closes the Move control from the keyboard', async () => {
    await board(pipelineClient());
    const trigger = button('Move Apollo') as HTMLButtonElement;
    await click(trigger);
    const list = card('Apollo')?.querySelector('.record-board__move-list') as HTMLElement;
    expect(plain(list.getAttribute('aria-label'))).toBe('Move Apollo to');
    expect([...list.querySelectorAll('button')].map(item => item.textContent)).toEqual(['Quoted', 'Won', 'Lost']);
    expect(document.activeElement?.textContent).toBe('Quoted');
    await act(async () => { list.dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowDown', bubbles: true})); });
    expect(document.activeElement?.textContent).toBe('Won');
    expect(plain(document.activeElement?.getAttribute('aria-label'))).toBe('Close as Won');
    await act(async () => { list.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    expect(card('Apollo')?.querySelector('.record-board__move-list')).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(trigger.getAttribute('aria-expanded')).toBe('false');
  });

  it('puts the card back on a conflict, says why and offers to reload', async () => {
    const client = pipelineClient();
    await board(client);
    await client.updateRecord('custom:project', '0000000000000001', 1, {'custom:code': 'AP-2'});
    await moveWithMenu('Apollo', 'Quoted');
    expect(cards('Open')).toEqual(['Apollo']);
    expect(cards('Quoted')).toEqual([]);
    expect(text()).toContain('Apollo changed since the board loaded, so it stays where it was.');
    expect(container.querySelector('.record-board__toast')).toBeNull();
    const list = vi.spyOn(client, 'listRecords');
    await click(button('Reload the board'));
    expect(list).toHaveBeenCalled();
  });

  it('puts the card back when the server refuses the move, with the server\'s reasons', async () => {
    const client = pipelineClient();
    await board(client);
    vi.spyOn(client, 'updateRecord').mockRejectedValueOnce(new ObjectsApiError('invalid', 'records.validation_failed', [{field: 'custom:code', code: 'rules.quote_needs_code', detail: 'A quoted project needs a code.'}]));
    await moveWithMenu('Apollo', 'Quoted');
    expect(cards('Open')).toEqual(['Apollo']);
    expect(text()).toContain('Apollo needs other values before it can move to Quoted.');
    expect(text()).toContain('A quoted project needs a code.');
    vi.spyOn(client, 'updateRecord').mockRejectedValueOnce(new ObjectsApiError('invalid', 'validation.failed', [{field: 'custom:code', code: 'records.value_required', detail: 'Code is required'}]));
    await moveWithMenu('Apollo', 'Quoted');
    expect(text().replace(/[\u2068\u2069]/g, '')).toContain(`Code: ${sourceText('issue.records.value_required')}`);
    vi.spyOn(client, 'updateRecord').mockRejectedValueOnce(new ObjectsApiError('denied', 'records.denied'));
    await moveWithMenu('Apollo', 'Quoted');
    expect(cards('Open')).toEqual(['Apollo']);
    expect(text()).toContain('You do not have permission to move Apollo.');
  });

  it('pages a long column and opens a card\'s record', async () => {
    const client = pipelineClient();
    for (let index = 0; index < BOARD_PAGE + 2; index += 1) await client.createRecord('custom:project', {name: `Extra ${String(index).padStart(2, '0')}`, 'custom:status': 'open'});
    const {onOpen} = await board(client);
    expect(cards('Open')).toHaveLength(BOARD_PAGE);
    expect(column('Open')?.querySelector('.record-board__count')?.textContent).toBe(`${BOARD_PAGE}+`);
    await click(button('Load more'));
    expect(cards('Open')).toHaveLength(BOARD_PAGE + 3);
    expect(button('Load more')).toBeUndefined();
    await click(button('Apollo'));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({id: '0000000000000001'}));
  });

  it('keeps a moved card when its new column\'s first page arrives after the move but before the save', async () => {
    const client = pipelineClient();
    const list = client.listRecords.bind(client);
    const update = client.updateRecord.bind(client);
    let releaseList: () => void = () => undefined;
    let releaseUpdate: () => void = () => undefined;
    // Quoted's first page is read before the move, so it comes back without Apollo.
    vi.spyOn(client, 'listRecords').mockImplementation((apiName, query, signal) => {
      const snapshot = list(apiName, query, signal);
      if (query.filters?.['custom:status'] !== 'quoted') return snapshot;
      return new Promise(resolve => { releaseList = () => resolve(snapshot); });
    });
    vi.spyOn(client, 'updateRecord').mockImplementation((...args) => new Promise((resolve, reject) => {
      releaseUpdate = () => { update(...args).then(resolve, reject); };
    }));
    await board(client);
    await moveWithMenu('Apollo', 'Quoted');
    await act(async () => { releaseList(); });
    await settle();
    await act(async () => { releaseUpdate(); });
    await settle();
    expect(cards('Open')).toEqual([]);
    expect(cards('Quoted')).toEqual(['Apollo']);
  });

  it('shows a card moved into a partly loaded column once, when Load more brings it again', async () => {
    const client = pipelineClient();
    for (let index = 0; index < BOARD_PAGE + 2; index += 1) await client.createRecord('custom:project', {name: `Extra ${String(index).padStart(2, '0')}`, 'custom:status': 'quoted'});
    // "Zulu" sorts after every loaded "Quoted" card, so the next page returns it again.
    await client.createRecord('custom:project', {name: 'Zulu', 'custom:status': 'open'});
    await board(client);
    await moveWithMenu('Zulu', 'Quoted');
    expect(cards('Quoted')[0]).toBe('Zulu');
    await click([...(column('Quoted')?.querySelectorAll('button') ?? [])].find(item => item.textContent === 'Load more'));
    const quoted = cards('Quoted');
    expect(quoted.filter(name => name === 'Zulu')).toHaveLength(1);
    expect(new Set(quoted).size).toBe(quoted.length);
  });

  it('hides dragging and Move without edit access to the object or the field', async () => {
    const client = pipelineClient();
    const object = await client.describe('custom:project');
    const field = boardFieldOf(object)!;
    for (const [shown, grouping] of [[{...object, access: {...object.access, edit: false}}, field], [object, {...field, access: {read: true, edit: false}}]] as const) {
      await act(async () => { root.render(<RecordBoard key={String(shown.access.edit)} client={client} object={shown} field={grouping} onOpen={vi.fn()} />); });
      await settle();
      expect(card('Apollo')).toBeDefined();
      expect(button('Move Apollo')).toBeUndefined();
      expect(container.querySelector('.record-board__grip')).toBeNull();
      expect(container.querySelector('[data-draggable]')).toBeNull();
    }
  });
});

describe('dragging a card', () => {
  const pointer = (type: string, init: PointerEventInit) => new PointerEvent(type, {bubbles: true, cancelable: true, isPrimary: true, pointerId: 1, button: 0, ...init});

  /** Points the browser's hit test at `label`'s column. */
  const hover = (label: string | null) => {
    document.elementFromPoint = () => (label ? column(label) ?? null : null);
  };

  it('moves a card dropped on another column, with a mouse', async () => {
    const client = pipelineClient();
    await board(client);
    const update = vi.spyOn(client, 'updateRecord');
    const apollo = card('Apollo') as HTMLElement;
    hover('Open');
    await act(async () => { apollo.dispatchEvent(pointer('pointerdown', {pointerType: 'mouse', clientX: 50, clientY: 50})); });
    hover('Quoted');
    await act(async () => { window.dispatchEvent(pointer('pointermove', {pointerType: 'mouse', clientX: 300, clientY: 60})); });
    // The card is lifted, leaves a slot, and the column under it offers to take it.
    expect(container.querySelector('.record-board__ghost')).not.toBeNull();
    expect(card('Apollo')?.hasAttribute('data-source')).toBe(true);
    expect(column('Quoted')?.hasAttribute('data-drop-target')).toBe(true);
    expect(plain(column('Quoted')?.querySelector('.record-board__drop')?.textContent)).toBe('Drop to move to Quoted');
    await act(async () => { window.dispatchEvent(pointer('pointerup', {pointerType: 'mouse', clientX: 300, clientY: 60})); });
    await settle();
    expect(update).toHaveBeenCalledWith('custom:project', '0000000000000001', 1, {'custom:status': 'quoted'});
    expect(cards('Quoted')).toEqual(['Apollo']);
    expect(container.querySelector('.record-board__ghost')).toBeNull();
  });

  it('lets a finger scroll the columns, lifts the card after a long press, and cancels with Escape', async () => {
    const client = pipelineClient();
    await board(client);
    const update = vi.spyOn(client, 'updateRecord');
    vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
    hover('Open');
    // A finger that moves at once is scrolling: no lift, even after the long press.
    await act(async () => { card('Apollo')?.dispatchEvent(pointer('pointerdown', {pointerType: 'touch', clientX: 50, clientY: 50})); });
    await act(async () => { window.dispatchEvent(pointer('pointermove', {pointerType: 'touch', clientX: 90, clientY: 52})); });
    await act(async () => { vi.advanceTimersByTime(LONG_PRESS_MS + 50); });
    expect(container.querySelector('.record-board__ghost')).toBeNull();
    await act(async () => { window.dispatchEvent(pointer('pointerup', {pointerType: 'touch', clientX: 90, clientY: 52})); });
    // A finger that rests lifts the card.
    await act(async () => { card('Apollo')?.dispatchEvent(pointer('pointerdown', {pointerType: 'touch', clientX: 50, clientY: 50})); });
    await act(async () => { vi.advanceTimersByTime(LONG_PRESS_MS - 50); });
    expect(container.querySelector('.record-board__ghost')).toBeNull();
    await act(async () => { vi.advanceTimersByTime(100); });
    expect(container.querySelector('.record-board__ghost')).not.toBeNull();
    expect(plain(container.querySelector('[aria-live]')?.textContent)).toContain('Apollo lifted.');
    hover('Quoted');
    await act(async () => { window.dispatchEvent(pointer('pointermove', {pointerType: 'touch', clientX: 300, clientY: 60})); });
    expect(column('Quoted')?.hasAttribute('data-drop-target')).toBe(true);
    await act(async () => { window.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    expect(container.querySelector('.record-board__ghost')).toBeNull();
    expect(plain(container.querySelector('[aria-live]')?.textContent)).toBe('Move cancelled. Apollo stays in Open.');
    await act(async () => { window.dispatchEvent(pointer('pointerup', {pointerType: 'touch', clientX: 300, clientY: 60})); });
    vi.useRealTimers();
    await settle();
    expect(update).not.toHaveBeenCalled();
    expect(cards('Open')).toEqual(['Apollo']);
  });
});

describe('Undo after a move', () => {
  it('runs out after a few seconds, but not while focus is in it', async () => {
    vi.useFakeTimers({toFake: ['setTimeout', 'clearTimeout']});
    const onExpire = vi.fn();
    await act(async () => { root.render(<BoardUndoToast message="Moved" busy={false} onUndo={vi.fn()} onExpire={onExpire} />); });
    const undo = container.querySelector('button') as HTMLButtonElement;
    await act(async () => { undo.focus(); });
    await act(async () => { vi.advanceTimersByTime(UNDO_MS * 2); });
    expect(onExpire).not.toHaveBeenCalled();
    await act(async () => { undo.blur(); });
    await act(async () => { vi.advanceTimersByTime(UNDO_MS - 100); });
    expect(onExpire).not.toHaveBeenCalled();
    await act(async () => { vi.advanceTimersByTime(200); });
    expect(onExpire).toHaveBeenCalledTimes(1);
  });
});

describe('the object home view switch', () => {
  it('opens the record form with a closing value set, and moves the card when it is saved (ADR 0037 §2)', async () => {
    const client = pipelineClient();
    const update = vi.spyOn(client, 'updateRecord');
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={vi.fn()} requestedView="board" />); });
    await settle();
    await moveWithMenu('Apollo', 'Won');
    expect(update).not.toHaveBeenCalled();
    const dialog = document.querySelector('[role="dialog"]') as HTMLElement;
    expect(plain(dialog.textContent)).toContain('Close as Won');
    const save = [...dialog.querySelectorAll('button')].find(item => item.textContent === 'Save');
    await click(save);
    await settle();
    expect(update).toHaveBeenCalledWith('custom:project', '0000000000000001', 1, expect.objectContaining({'custom:status': 'won'}));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(cards('Open')).toEqual([]);
    expect(plain(container.querySelector('.record-board__toast')?.textContent)).toContain('“Apollo” moved to Won');
  });

  it('switches to the board and remembers the choice per object', async () => {
    const client = createFixtureObjectsClient();
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={vi.fn()} />); });
    await settle();
    expect(container.querySelector('table')).not.toBeNull();
    await click(button('Board'));
    expect(container.querySelector('.record-board')).not.toBeNull();
    expect(container.querySelector('table')).toBeNull();
    expect(window.localStorage.getItem('limiara.objects.view.custom:project')).toBe('board');
    // A later visit opens on the board.
    act(() => root.unmount());
    root = createRoot(container);
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={vi.fn()} />); });
    await settle();
    expect(container.querySelector('.record-board')).not.toBeNull();
  });

  it('keeps an address that asks for a view in step with the view chosen (ADR 0041 §6)', async () => {
    const client = createFixtureObjectsClient();
    const onNavigate = vi.fn();
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={onNavigate} requestedView="board" />); });
    await settle();
    expect(container.querySelector('.record-board')).not.toBeNull();
    await act(async () => { button('Table')?.click(); });
    // The address follows, so the app's Board item opens the board again and a reload keeps the table.
    expect(onNavigate).toHaveBeenLastCalledWith('/o/custom%3Aproject?view=list');
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={onNavigate} requestedView="table" />); });
    await settle();
    expect(container.querySelector('table')).not.toBeNull();
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={onNavigate} requestedView="board" />); });
    await settle();
    expect(container.querySelector('.record-board')).not.toBeNull();
  });

  it('leaves an address without a view alone when the view changes', async () => {
    const client = createFixtureObjectsClient();
    const onNavigate = vi.fn();
    await act(async () => { root.render(<ObjectHome client={client} apiName="custom:project" onNavigate={onNavigate} />); });
    await settle();
    await act(async () => { button('Board')?.click(); });
    expect(onNavigate).not.toHaveBeenCalled();
  });
});
