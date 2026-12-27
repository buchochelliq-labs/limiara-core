// @vitest-environment happy-dom
import {readFileSync} from 'node:fs';
import {dirname, join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {act} from 'react';
import {createRoot, type Root} from 'react-dom/client';
import {afterEach, beforeEach, describe, expect, it, vi} from 'vitest';
import {ObjectsApiError, type ObjectDescription, type ObjectRecord, type ObjectsClient} from './api';
import {NavigationContext, type NavigationApp} from '../device/navigation';
import {DirectionsProvider} from './Directions';
import {OnlyHereContext} from '../shell/onlyHere';
import {ObjectHome} from './ObjectPages';
import {movedEnd} from './calendarRange';
import {completionOption, rowActionsFor, runsOnFullSwipe, scheduleEndOf, scheduleFieldOf, telHref} from './rowActions';
import {createRowsFixtureClient, ROWS_ADDRESS, ROWS_ENDS, ROWS_OBJECT, ROWS_PHONE, ROWS_STARTS, ROWS_STATUS, rowsFixtureObject, rowsFixtureRecords} from './rowsFixture';
import {ACTION_WIDTH, beginSwipe, endSwipe, moveSwipe, restingOffset, SWIPE_SLOP, type SwipeLimits} from './swipeGesture';

(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const plain = (text: string | null | undefined) => (text ?? '').replace(/[\u2068\u2069]/g, '');
const kinds = (actions: {kind: string}[]) => actions.map(action => action.kind);
const record = (index: number): ObjectRecord => rowsFixtureRecords()[index]!;

describe('row actions from metadata and rights', () => {
  const object = rowsFixtureObject();

  it('offers Call, Navigate and Done leading, Reschedule and Delete trailing', () => {
    const actions = rowActionsFor(object, record(0));
    expect(kinds(actions)).toEqual(['call', 'navigate', 'done', 'reschedule', 'delete']);
    expect(actions.map(action => action.side)).toEqual(['leading', 'leading', 'leading', 'trailing', 'trailing']);
    const call = actions[0]!;
    expect(call.kind === 'call' && call.href).toBe('tel:+351912345678');
    const navigate = actions[1]!;
    expect(navigate.kind === 'navigate' && navigate.href).toBe('https://maps.apple.com/?daddr=Rua%20Augusta%20100,%20Lisboa,%201100-053,%20PT');
    const done = actions[2]!;
    expect(done.kind === 'done' && done.option.value).toBe('done');
    expect(actions.filter(runsOnFullSwipe).map(action => action.kind)).toEqual(['call', 'navigate']);
  });

  it('keeps the international value in tel: links and refuses values with no digits', () => {
    expect(telHref('+351 912 345 678')).toBe('tel:+351912345678');
    expect(telHref('+44 (20) 7946-0958')).toBe('tel:+442079460958');
    expect(telHref('ext. none')).toBeNull();
    expect(telHref({masked: '•••'})).toBeNull();
    expect(telHref(null)).toBeNull();
  });

  it('leaves out links with nothing to open, or fields the member cannot read', () => {
    expect(kinds(rowActionsFor(object, record(2)))).not.toContain('call');
    const hidden = {...object, fields: object.fields.map(field => field.apiName === ROWS_PHONE || field.apiName === ROWS_ADDRESS ? {...field, access: {read: false, edit: false}} : field)};
    expect(kinds(rowActionsFor(hidden, record(0)))).toEqual(['done', 'reschedule', 'delete']);
    const masked = {...record(0), values: {...record(0).values, [ROWS_PHONE]: {masked: '••• 678'}, [ROWS_ADDRESS]: {masked: 'Lisboa'}}};
    expect(kinds(rowActionsFor(object, masked))).toEqual(['done', 'reschedule', 'delete']);
  });

  it('offers Done only for one positive closing value of the path field, on records not yet closed', () => {
    expect(kinds(rowActionsFor(object, record(4)))).not.toContain('done');
    const cancelled = {...record(0), values: {...record(0).values, [ROWS_STATUS]: 'cancelled'}};
    expect(kinds(rowActionsFor(object, cancelled))).not.toContain('done');
    const status = object.fields.find(field => field.apiName === ROWS_STATUS)!;
    const twoPositive = {...status, options: [...status.options, {value: 'won', label: 'Won', active: true, default: false, outcome: 'positive' as const}]};
    expect(completionOption(twoPositive)).toBeUndefined();
    expect(kinds(rowActionsFor({...object, fields: object.fields.map(field => field.apiName === ROWS_STATUS ? twoPositive : field)}, record(0)))).not.toContain('done');
    expect(kinds(rowActionsFor({...object, pathField: null}, record(0)))).not.toContain('done');
  });

  it('offers Reschedule only for a declared date field the member may change', () => {
    expect(scheduleFieldOf(object)?.apiName).toBe(ROWS_STARTS);
    expect(scheduleFieldOf({...object, calendarStart: undefined})).toBeUndefined();
    expect(scheduleFieldOf({...object, calendarStart: 'custom:client_name'})).toBeUndefined();
    const locked = {...object, fields: object.fields.map(field => field.apiName === ROWS_STARTS ? {...field, access: {read: true, edit: false}} : field)};
    expect(kinds(rowActionsFor(locked, record(0)))).not.toContain('reschedule');
  });

  it('moves the declared end with the start, and needs both editable (ADR 0041 §4)', () => {
    const reschedule = (target: ObjectDescription) => rowActionsFor(target, record(0)).find(action => action.kind === 'reschedule');
    const withEnd = reschedule(object);
    expect(withEnd?.kind === 'reschedule' && withEnd.end?.apiName).toBe(ROWS_ENDS);
    // A member who may not change the end is offered no Reschedule, which would leave it behind.
    const endLocked = {...object, fields: object.fields.map(field => field.apiName === ROWS_ENDS ? {...field, access: {read: true, edit: false}} : field)};
    expect(reschedule(endLocked)).toBeUndefined();
    // No end declared, or one the server hides from the member: the start moves alone.
    const startOnly = reschedule({...object, calendarEnd: undefined});
    expect(startOnly?.kind === 'reschedule' && startOnly.end).toBeUndefined();
    // An end of another type than the start is not one.
    expect(scheduleEndOf({...object, calendarEnd: 'custom:client_name'})).toBeUndefined();
  });

  it('works out the end that keeps a schedule\'s length', () => {
    expect(movedEnd({type: 'date_time'}, '2027-01-04T09:00:00.000Z', '2027-01-05T11:30:00.000Z', '2027-01-04T10:15:00.000Z')).toBe('2027-01-05T12:45:00.000Z');
    expect(movedEnd({type: 'date'}, '2027-01-04', '2027-02-01', '2027-01-06')).toBe('2027-02-03');
    // Nothing to move without both old values, or with one that is not a time.
    expect(movedEnd({type: 'date_time'}, null, '2027-01-05T11:30:00.000Z', '2027-01-04T10:15:00.000Z')).toBeUndefined();
    expect(movedEnd({type: 'date_time'}, '2027-01-04T09:00:00.000Z', '2027-01-05T11:30:00.000Z', null)).toBeUndefined();
    expect(movedEnd({type: 'date'}, 'soon', '2027-02-01', '2027-01-06')).toBeUndefined();
    // Six fractional digits, as the server sends them, read the same in every engine; other types have no end to move.
    expect(movedEnd({type: 'date_time'}, '2027-01-04T09:00:00.000000Z', '2027-01-05T09:00:00.000000Z', '2027-01-04T10:15:00.123456Z')).toBe('2027-01-05T10:15:00.123Z');
    expect(movedEnd({type: 'text'}, 'a', 'b', 'c')).toBeUndefined();
  });

  it('hides writes the member cannot perform, and keeps the links', () => {
    expect(kinds(rowActionsFor(rowsFixtureObject({edit: false}), record(0)))).toEqual(['call', 'navigate', 'delete']);
    expect(kinds(rowActionsFor(rowsFixtureObject({delete: false}), record(0)))).toEqual(['call', 'navigate', 'done', 'reschedule']);
    const rights = {read: true, edit: false, delete: false, share: false, transfer: false};
    expect(kinds(rowActionsFor(object, {...record(0), rights}))).toEqual(['call', 'navigate']);
    expect(rowActionsFor(object, {...record(0), isDeleted: true})).toEqual([]);
  });
});

describe('the swipe gesture', () => {
  const limits: SwipeLimits = {leading: 3 * ACTION_WIDTH, trailing: 2 * ACTION_WIDTH, width: 390, fullSwipe: true};

  it('waits for the slop, then never takes a mostly vertical move', () => {
    const start = beginSwipe(100, 100);
    expect(moveSwipe(start, 100 + SWIPE_SLOP - 1, 100, limits).phase).toBe('pending');
    const vertical = moveSwipe(start, 108, 130, limits);
    expect(vertical.phase).toBe('vertical');
    // Once scrolling, a sideways move later never becomes a swipe.
    expect(moveSwipe(vertical, 300, 130, limits).phase).toBe('vertical');
    expect(endSwipe(vertical, limits)).toEqual({open: null, full: false});
    expect(moveSwipe(start, 112, 112, limits).phase).toBe('vertical');
  });

  it('follows a sideways move and opens past half the panel', () => {
    const start = beginSwipe(100, 100);
    const right = moveSwipe(start, 250, 104, limits);
    expect(right).toMatchObject({phase: 'horizontal', offset: 150});
    expect(endSwipe(right, limits)).toEqual({open: 'leading', full: false});
    expect(endSwipe(moveSwipe(start, 180, 100, limits), limits)).toEqual({open: null, full: false});
    const left = moveSwipe(start, 0, 100, limits);
    expect(left).toMatchObject({offset: -100});
    expect(endSwipe(left, limits)).toEqual({open: 'trailing', full: false});
  });

  it('resists past the trailing panel and never runs a trailing action on a full swipe', () => {
    const far = moveSwipe(beginSwipe(390, 100), 0, 100, limits);
    expect(far.phase === 'horizontal' && far.offset).toBeCloseTo(-(limits.trailing + (390 - limits.trailing) / 3));
    expect(endSwipe(far, limits)).toEqual({open: 'trailing', full: false});
  });

  it('runs the first leading action only on a long swipe, and only where it is allowed', () => {
    const long = moveSwipe(beginSwipe(0, 100), 340, 100, limits);
    expect(endSwipe(moveSwipe(beginSwipe(0, 100), 290, 100, limits), limits)).toEqual({open: 'leading', full: false});
    expect(endSwipe(long, limits)).toEqual({open: null, full: true});
    const notAllowed = {...limits, fullSwipe: false};
    const held = moveSwipe(beginSwipe(0, 100), 330, 100, notAllowed);
    expect(held.phase === 'horizontal' && held.offset).toBeLessThan(330);
    expect(endSwipe(held, notAllowed)).toEqual({open: 'leading', full: false});
    // Without a known width (before layout), no swipe is ever full.
    expect(endSwipe(moveSwipe(beginSwipe(0, 100), 330, 100, {...limits, width: 0}), {...limits, width: 0}).full).toBe(false);
  });

  it('starts from where an open row rests, so it can be dragged closed', () => {
    expect(restingOffset('leading', limits)).toBe(limits.leading);
    expect(restingOffset('trailing', limits)).toBe(-limits.trailing);
    const closing = moveSwipe(beginSwipe(300, 100, limits.leading), 120, 100, limits);
    expect(endSwipe(closing, limits, 'leading')).toEqual({open: null, full: false});
    // A tap leaves an open row to the list.
    expect(endSwipe(beginSwipe(10, 10, limits.leading), limits, 'leading')).toEqual({open: 'leading', full: false});
  });

  it('does not move toward a side with no actions', () => {
    const none = {...limits, leading: 0, fullSwipe: false};
    expect(moveSwipe(beginSwipe(0, 0), 100, 0, none)).toMatchObject({offset: 0});
  });
});

describe('record rows on a phone', () => {
  let container: HTMLDivElement;
  let root: Root;
  const widthDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth');
  beforeEach(() => {
    container = document.createElement('div');
    document.body.append(container);
    root = createRoot(container);
    window.localStorage.clear();
    vi.spyOn(window, 'matchMedia').mockImplementation(query => ({matches: query.includes('48rem'), media: query, onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false}) as MediaQueryList);
    Object.defineProperty(HTMLElement.prototype, 'offsetWidth', {configurable: true, get: () => 390});
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    document.querySelectorAll('.ui-modal-backdrop, .ui-modal').forEach(item => item.remove());
    vi.restoreAllMocks();
    if (widthDescriptor) Object.defineProperty(HTMLElement.prototype, 'offsetWidth', widthDescriptor);
  });

  const settle = () => act(async () => { for (let i = 0; i < 4; i += 1) await new Promise(resolve => setTimeout(resolve, 0)); });
  const click = async (element: Element | null | undefined) => { await act(async () => { (element as HTMLElement).click(); }); await settle(); };
  const row = (name: string) => [...container.querySelectorAll<HTMLLIElement>('.record-row')].find(item => item.querySelector('.record-row__name')?.textContent === name)!;
  const content = (name: string) => row(name).querySelector<HTMLElement>('.record-row__content')!;
  const pointer = (target: Element, type: string, x: number, y: number) => act(async () => {
    target.dispatchEvent(new PointerEvent(type, {bubbles: true, cancelable: true, clientX: x, clientY: y, pointerId: 1, pointerType: 'touch', button: 0}));
  });
  const swipe = async (name: string, from: number, to: number, dy = 0) => {
    const target = content(name);
    await pointer(target, 'pointerdown', from, 100);
    await pointer(target, 'pointermove', from + (to - from) / 2, 100 + dy / 2);
    await pointer(target, 'pointermove', to, 100 + dy);
    await pointer(target, 'pointerup', to, 100 + dy);
    await settle();
  };
  // What a touch browser sends after a pointer is lifted: a click, with a click count, where the finger left the screen.
  const compatClick = (target: Element, x: number, y: number) => act(async () => {
    target.dispatchEvent(new MouseEvent('click', {bubbles: true, cancelable: true, clientX: x, clientY: y, detail: 1}));
  });
  const tap = async (target: Element, x = 60, y = 100) => {
    await pointer(target, 'pointerdown', x, y);
    await pointer(target, 'pointerup', x, y);
    await compatClick(target, x, y);
    await settle();
  };
  const openMenu = async (name: string) => click(row(name).querySelector('.record-row__more-button'));
  const menuItem = (label: string) => [...container.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(item => plain(item.textContent).startsWith(label));

  async function home(client: ObjectsClient, onNavigate = vi.fn()) {
    await act(async () => { root.render(<ObjectHome client={client} apiName={ROWS_OBJECT} onNavigate={onNavigate} />); });
    await settle();
    return onNavigate;
  }

  it('lists rows instead of the table, each opening its record', async () => {
    const onNavigate = await home(createRowsFixtureClient());
    expect(container.querySelector('.object-table')).toBeNull();
    const rows = container.querySelector('ul.record-rows');
    expect(rows?.getAttribute('aria-label')).toBe('Appointments');
    expect(row('Boiler service').textContent).toContain('Next');
    // Vertical panning stays the browser's, and reduced motion drops the slide.
    const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'objects.css'), 'utf8');
    expect(/\.record-row__content \{[^}]*touch-action: pan-y/.test(css)).toBe(true);
    expect(/prefers-reduced-motion: reduce\) \{\s*\.record-row__content \{ transition: none; \}/.test(css)).toBe(true);
    await click(row('Boiler service').querySelector('.record-row__name'));
    expect(onNavigate).toHaveBeenCalledWith(`/o/${encodeURIComponent(ROWS_OBJECT)}/apt0000000000001`);
  });

  it('offers in the ••• menu exactly the actions the swipe reveals', async () => {
    await home(createRowsFixtureClient());
    const swiped = [...row('Boiler service').querySelectorAll('.record-row__action')].map(item => item.className.replace(/.*--/, ''));
    expect(swiped).toEqual(['call', 'navigate', 'done', 'reschedule', 'delete']);
    // The revealed buttons are for the finger; assistive technology uses the menu.
    expect(row('Boiler service').querySelector('.record-row__actions')?.getAttribute('aria-hidden')).toBe('true');
    const button = row('Boiler service').querySelector('.record-row__more-button')!;
    expect(button.getAttribute('aria-haspopup')).toBe('menu');
    expect(plain(button.getAttribute('aria-label'))).toBe('Actions for Boiler service');
    await openMenu('Boiler service');
    expect(button.getAttribute('aria-expanded')).toBe('true');
    const items = [...container.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    expect(items.map(item => item.className.includes('danger') ? 'delete' : item.tagName === 'A' ? (item.getAttribute('href')?.startsWith('tel:') ? 'call' : 'navigate') : plain(item.textContent).startsWith('Mark as') ? 'done' : 'reschedule')).toEqual(swiped);
    expect(document.activeElement).toBe(items[0]);
    expect(items[0]?.getAttribute('href')).toBe('tel:+351912345678');
    expect(items[1]?.getAttribute('target')).toBe('_blank');
    expect(items[1]?.getAttribute('rel')).toBe('noopener noreferrer');
    await act(async () => { items[0]!.dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowDown', bubbles: true})); });
    expect(document.activeElement).toBe(items[1]);
    await act(async () => { items[1]!.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true})); });
    await settle();
    expect(container.querySelector('[role="menu"]')).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it('opens one row at a time, keeps vertical moves for scrolling and closes on a tap elsewhere', async () => {
    const onNavigate = await home(createRowsFixtureClient());
    await swipe('Boiler service', 50, 200);
    expect(row('Boiler service').dataset.open).toBe('leading');
    expect(content('Boiler service').style.transform).toBe(`translateX(${3 * ACTION_WIDTH}px)`);
    await swipe('Air-con repair', 300, 180);
    expect(row('Air-con repair').dataset.open).toBe('trailing');
    expect(row('Boiler service').dataset.open).toBeUndefined();
    // A tap on the open row closes it and does not open the record.
    await tap(row('Air-con repair').querySelector('.record-row__name')!);
    expect(row('Air-con repair').dataset.open).toBeUndefined();
    expect(onNavigate).not.toHaveBeenCalled();
    // A mostly vertical drag is a scroll.
    await swipe('Heat pump survey', 100, 130, 60);
    expect(row('Heat pump survey').dataset.open).toBeUndefined();
    // A tap outside the row closes it.
    await swipe('Boiler service', 50, 200);
    await act(async () => { document.body.dispatchEvent(new PointerEvent('pointerdown', {bubbles: true})); });
    await settle();
    expect(row('Boiler service').dataset.open).toBeUndefined();
  });

  it('keeps a swiped row open through the click that ends the swipe, and closes it on a later tap', async () => {
    const onNavigate = await home(createRowsFixtureClient());
    const name = row('Boiler service').querySelector('.record-row__name')!;
    await pointer(name, 'pointerdown', 50, 100);
    await pointer(name, 'pointermove', 125, 100);
    await pointer(name, 'pointermove', 200, 100);
    await pointer(name, 'pointerup', 200, 100);
    expect(row('Boiler service').dataset.open).toBe('leading');
    // The browser's click for the same gesture neither closes the row nor opens the record.
    await compatClick(name, 200, 100);
    await settle();
    expect(row('Boiler service').dataset.open).toBe('leading');
    expect(content('Boiler service').style.transform).toBe(`translateX(${3 * ACTION_WIDTH}px)`);
    expect(onNavigate).not.toHaveBeenCalled();
    // A separate tap on the open row closes it, still without opening the record.
    await tap(name);
    expect(row('Boiler service').dataset.open).toBeUndefined();
    expect(onNavigate).not.toHaveBeenCalled();
    // Closed, the next tap opens the record as usual.
    await tap(name);
    expect(onNavigate).toHaveBeenCalledWith(`/o/${encodeURIComponent(ROWS_OBJECT)}/apt0000000000001`);
  });

  it('follows the first leading link on a full swipe', async () => {
    await home(createRowsFixtureClient());
    const followed = vi.fn();
    const link = row('Boiler service').querySelector<HTMLAnchorElement>('.record-row__action--call')!;
    link.addEventListener('click', event => { event.preventDefault(); followed(link.getAttribute('href')); });
    await swipe('Boiler service', 5, 370);
    expect(followed).toHaveBeenCalledWith('tel:+351912345678');
    expect(row('Boiler service').dataset.open).toBeUndefined();
  });

  it('gives Navigate the phone\u2019s chosen maps app, on the swipe and in the menu', async () => {
    window.localStorage.setItem('limiara.navigation.app.v1', 'waze');
    const phone = {apps: async () => [{id: 'apple', name: 'Apple Maps'}, {id: 'waze', name: 'Waze'}] as NavigationApp[], open: vi.fn(async () => true)};
    await act(async () => { root.render(<NavigationContext.Provider value={phone}><DirectionsProvider><ObjectHome client={createRowsFixtureClient()} apiName={ROWS_OBJECT} onNavigate={() => undefined} /></DirectionsProvider></NavigationContext.Provider>); });
    await settle();
    await click(row('Boiler service').querySelector('.record-row__action--navigate'));
    expect(phone.open).toHaveBeenCalledTimes(1);
    await openMenu('Boiler service');
    await click(menuItem('Directions to'));
    expect(phone.open).toHaveBeenCalledTimes(2);
    expect(phone.open).toHaveBeenLastCalledWith('waze', {address: 'Rua Augusta 100, Lisboa, 1100-053, PT'});
  });

  it('says that other records point to it when that is why a delete is refused', async () => {
    const client = createRowsFixtureClient();
    // The server answers 409, as it does when the list is out of date.
    vi.spyOn(client, 'deleteRecord').mockRejectedValueOnce(new ObjectsApiError('conflict', 'records.delete_restricted'));
    await home(client);
    await openMenu('Air-con repair');
    await click(menuItem('Delete'));
    await click([...row('Air-con repair').querySelectorAll('[role="alertdialog"] button')].find(item => item.textContent === 'Delete'));
    const said = plain(container.querySelector('.ui-alert')?.textContent);
    expect(said).toBe('Air-con repair cannot be deleted while other records point to it.');
  });

  it('promises no number of days before a delete in a workspace kept only on this device', async () => {
    await act(async () => { root.render(<OnlyHereContext.Provider value><ObjectHome client={createRowsFixtureClient()} apiName={ROWS_OBJECT} onNavigate={() => undefined} /></OnlyHereContext.Provider>); });
    await settle();
    await openMenu('Air-con repair');
    await click(menuItem('Delete'));
    const dialog = row('Air-con repair').querySelector('[role="alertdialog"]')!;
    expect(dialog.textContent).toContain('where it can be restored until the day shown there.');
    expect(dialog.textContent).not.toContain('15 days');
  });

  it('asks before deleting, then deletes through the API with the version', async () => {
    const client = createRowsFixtureClient();
    const remove = vi.spyOn(client, 'deleteRecord');
    await home(client);
    await openMenu('Air-con repair');
    await click(menuItem('Delete'));
    expect(remove).not.toHaveBeenCalled();
    const dialog = row('Air-con repair').querySelector('[role="alertdialog"]')!;
    expect(plain(dialog.textContent)).toContain('Delete Air-con repair?');
    expect(dialog.textContent).toContain('where it can be restored for 15 days.');
    await click([...dialog.querySelectorAll('button')].find(item => item.textContent === 'Cancel'));
    expect(row('Air-con repair').querySelector('[role="alertdialog"]')).toBeNull();
    expect(remove).not.toHaveBeenCalled();
    // The swiped Delete asks the same way.
    await swipe('Air-con repair', 300, 180);
    await click(row('Air-con repair').querySelector('.record-row__action--delete'));
    await click([...row('Air-con repair').querySelectorAll('[role="alertdialog"] button')].find(item => item.textContent === 'Delete'));
    expect(remove).toHaveBeenCalledWith(ROWS_OBJECT, 'apt0000000000002', 1);
    expect(row('Air-con repair')).toBeUndefined();
    expect(plain(container.textContent)).toContain('Air-con repair was moved to the recycle bin.');
  });

  it('marks a record done through the ordinary update', async () => {
    const client = createRowsFixtureClient();
    const update = vi.spyOn(client, 'updateRecord');
    await home(client);
    await swipe('Heat pump survey', 50, 200);
    await click(row('Heat pump survey').querySelector('.record-row__action--done'));
    expect(update).toHaveBeenCalledWith(ROWS_OBJECT, 'apt0000000000003', 1, {[ROWS_STATUS]: 'done'});
    expect(row('Heat pump survey').textContent).toContain('Done');
    expect(plain(container.textContent)).toContain('Heat pump survey is now Done.');
    expect(row('Heat pump survey').querySelector('.record-row__action--done')).toBeNull();
  });

  it('opens the form with the closing value set when completing needs more values', async () => {
    await home(createRowsFixtureClient({rejectUpdates: 'Add completion notes first.'}));
    await openMenu('Boiler service');
    await click(menuItem('Mark as Done'));
    expect(plain(document.querySelector('.ui-modal')?.textContent)).toContain('Close as Done');
    expect([...document.querySelectorAll<HTMLSelectElement>('.ui-modal select')].some(select => select.value === 'done')).toBe(true);
  });

  it('reschedules through the ordinary update, from the declared schedule field', async () => {
    const client = createRowsFixtureClient();
    const update = vi.spyOn(client, 'updateRecord');
    await home(client);
    await openMenu('Radiator flush');
    await click(menuItem('Reschedule'));
    const input = document.querySelector<HTMLInputElement>('.ui-modal input[type="datetime-local"]')!;
    expect(input.value).toMatch(/T15:30$/);
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      setter.call(input, '2027-01-04T10:15');
      input.dispatchEvent(new Event('input', {bubbles: true}));
    });
    await click([...document.querySelectorAll('.ui-modal button')].find(item => item.textContent === 'Reschedule'));
    // The end moves by as much, in the same save, so the visit keeps its length.
    expect(update).toHaveBeenCalledWith(ROWS_OBJECT, 'apt0000000000004', 1, {[ROWS_STARTS]: new Date(2027, 0, 4, 10, 15).toISOString(), [ROWS_ENDS]: new Date(2027, 0, 4, 11, 15).toISOString()});
    expect(plain(container.textContent)).toContain('Radiator flush was rescheduled.');
  });

  it('shows no write the member cannot perform', async () => {
    await home(createRowsFixtureClient({access: {edit: false, delete: false}}));
    expect([...row('Boiler service').querySelectorAll('.record-row__action')].map(item => item.className.replace(/.*--/, ''))).toEqual(['call', 'navigate']);
    await openMenu('Boiler service');
    expect(container.querySelectorAll('[role="menuitem"]')).toHaveLength(2);
  });
});
