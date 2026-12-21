// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {arrangeCards, cardLayoutKey, defaultWidgetSize, insertionIndex, layoutOf, moveCard, moveCardTo, parseCardLayout, readCardLayout, setCardHidden, setCardSize, writeCardLayout, MAX_STORED_CARD_IDS, type ArrangedCard} from './layout';

const card = (id: string, presentation = 'count') => ({id, presentation});
type Item = ArrangedCard<{id: string; presentation: string}>;
const ids = (arranged: Item[]) => arranged.map(item => `${item.card.id}${item.hidden ? ' (hidden)' : ''}${item.pinned ? ' (pinned)' : ''}`);
const sizes = (arranged: Item[]) => arranged.map(item => `${item.card.id}:${item.size}`);
const scope = {workspaceId: 'ws 1', memberId: 'usr.1', appId: 'p.x:jobs'};
const offered = [card('p:done'), card('p:list', 'list'), card('p:next', 'next'), card('p:report', 'report')];
const layout = (order: string[], hidden: string[] = [], chosen: Record<string, 'small' | 'medium' | 'large'> = {}) => ({order, hidden, sizes: chosen});

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
});

describe('a member\'s arrangement of Today', () => {
  it('keeps the app\'s order, next first, without a preference, each at its default size', () => {
    const arranged = arrangeCards(offered, undefined);
    expect(ids(arranged)).toEqual(['p:next (pinned)', 'p:done', 'p:list', 'p:report']);
    expect(sizes(arranged)).toEqual(['p:next:medium', 'p:done:small', 'p:list:medium', 'p:report:medium']);
    expect(defaultWidgetSize('count')).toBe('small');
    expect(defaultWidgetSize('next')).toBe('medium');
  });

  it('follows the stored order, sizes and hidden cards, next pinned first but hideable and resizable', () => {
    const arranged = arrangeCards(offered, layout(['p:report', 'p:done', 'p:list'], ['p:list', 'p:next'], {'p:next': 'large', 'p:done': 'medium'}));
    expect(ids(arranged)).toEqual(['p:next (hidden) (pinned)', 'p:report', 'p:done', 'p:list (hidden)']);
    expect(sizes(arranged)).toEqual(['p:next:large', 'p:report:medium', 'p:done:medium', 'p:list:medium']);
    // A stored order naming next does not move it.
    expect(ids(arrangeCards(offered, layout(['p:done', 'p:next'])))[0]).toBe('p:next (pinned)');
  });

  it('ignores stored ids of cards no longer offered, and adds newly offered cards at the end, shown', () => {
    const arranged = arrangeCards(offered, layout(['p:gone', 'p:list', 'p:done'], ['p:gone', 'p:other'], {'p:gone': 'large'}));
    expect(ids(arranged)).toEqual(['p:next (pinned)', 'p:list', 'p:done', 'p:report']);
    // Only offered cards are ever returned, whatever is stored.
    expect(arrangeCards([], layout(['p:done']))).toEqual([]);
  });

  it('moves shown cards up and down, passing over hidden ones, never past the ends or the pinned card', () => {
    const arranged = arrangeCards(offered, undefined);
    expect(ids(moveCard(arranged, 'p:list', -1))).toEqual(['p:next (pinned)', 'p:list', 'p:done', 'p:report']);
    expect(ids(moveCard(arranged, 'p:list', 1))).toEqual(['p:next (pinned)', 'p:done', 'p:report', 'p:list']);
    expect(ids(moveCard(arranged, 'p:done', -1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:report', 1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:next', 1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:missing', 1))).toEqual(ids(arranged));
    // With Done hidden, Report moving up passes it and lands before List.
    const hidden = setCardHidden(arranged, 'p:list', true);
    expect(ids(moveCard(hidden, 'p:report', -1))).toEqual(['p:next (pinned)', 'p:report', 'p:done', 'p:list (hidden)']);
    // A hidden card does not move.
    expect(ids(moveCard(hidden, 'p:list', -1))).toEqual(ids(hidden));
  });

  it('drops a card at a position among the shown cards, as a drag does', () => {
    const arranged = arrangeCards(offered, undefined);
    expect(ids(moveCardTo(arranged, 'p:done', 2))).toEqual(['p:next (pinned)', 'p:list', 'p:report', 'p:done']);
    expect(ids(moveCardTo(arranged, 'p:report', 0))).toEqual(['p:next (pinned)', 'p:report', 'p:done', 'p:list']);
    expect(ids(moveCardTo(arranged, 'p:list', 1))).toEqual(ids(arranged));
    expect(ids(moveCardTo(arranged, 'p:list', 3))).toEqual(ids(arranged));
    expect(ids(moveCardTo(arranged, 'p:list', -1))).toEqual(ids(arranged));
    expect(ids(moveCardTo(arranged, 'p:next', 0))).toEqual(ids(arranged));
    // Hidden cards stay beside the card that followed them.
    const hidden = setCardHidden(arranged, 'p:list', true);
    expect(ids(moveCardTo(hidden, 'p:done', 1))).toEqual(['p:next (pinned)', 'p:list (hidden)', 'p:report', 'p:done']);
  });

  it('resizes one card and keeps every size in the arrangement it stands for', () => {
    const arranged = setCardSize(arrangeCards(offered, undefined), 'p:done', 'large');
    expect(sizes(arranged)[1]).toBe('p:done:large');
    const hidden = setCardHidden(moveCard(arranged, 'p:report', -1), 'p:done', true);
    expect(layoutOf(hidden)).toEqual({
      order: ['p:done', 'p:report', 'p:list'],
      hidden: ['p:done'],
      sizes: {'p:next': 'medium', 'p:done': 'large', 'p:report': 'medium', 'p:list': 'medium'},
    });
    // The arrangement reads back as it was.
    expect(ids(arrangeCards(offered, layoutOf(hidden)))).toEqual(ids(hidden));
    expect(sizes(arrangeCards(offered, layoutOf(hidden)))).toEqual(sizes(hidden));
  });

  it('finds where a dragged widget lands from the pointer and the others\' boxes', () => {
    // Two columns: A small, B small on the first row; C medium on the second.
    const rects = [{left: 0, top: 0, width: 100, height: 80}, {left: 110, top: 0, width: 100, height: 80}, {left: 0, top: 90, width: 210, height: 80}];
    expect(insertionIndex({x: 50, y: -10}, rects)).toBe(0);
    expect(insertionIndex({x: 20, y: 40}, rects)).toBe(0);
    expect(insertionIndex({x: 80, y: 40}, rects)).toBe(1);
    expect(insertionIndex({x: 200, y: 40}, rects)).toBe(2);
    expect(insertionIndex({x: 50, y: 120}, rects)).toBe(2);
    expect(insertionIndex({x: 180, y: 120}, rects)).toBe(3);
    expect(insertionIndex({x: 50, y: 500}, rects)).toBe(3);
    expect(insertionIndex({x: 0, y: 0}, [])).toBe(0);
  });

  it('reads only a stored object of two bounded lists of ids, with sizes when there are any', () => {
    expect(parseCardLayout(JSON.stringify({order: ['a', 'b', 'a'], hidden: ['b']}))).toEqual({order: ['a', 'b'], hidden: ['b'], sizes: {}});
    expect(parseCardLayout(JSON.stringify({order: ['a'], hidden: [], sizes: {a: 'large', b: 'huge', '': 'small'}}))).toEqual({order: ['a'], hidden: [], sizes: {a: 'large'}});
    expect(parseCardLayout(JSON.stringify({order: ['a'], hidden: [], sizes: ['large']}))).toEqual({order: ['a'], hidden: [], sizes: {}});
    for (const text of [null, '', 'not json', '[]', '["a"]', 'null', '3', '{}', '{"order":["a"]}', '{"order":"a","hidden":[]}', '{"order":[1],"hidden":[]}', '{"order":[""],"hidden":[]}', JSON.stringify({order: ['x'.repeat(201)], hidden: []}), JSON.stringify({order: Array.from({length: MAX_STORED_CARD_IDS + 1}, (_, index) => `c${index}`), hidden: []}), JSON.stringify({order: [], hidden: [], pad: 'x'.repeat(20_000)})]) {
      expect(parseCardLayout(text), String(text).slice(0, 40)).toBeUndefined();
    }
  });

  it('is kept on this device per workspace, member and app, and forgotten on reset', () => {
    expect(cardLayoutKey(scope)).toBe('limiara.today.layout.ws%201.usr.1.p.x%3Ajobs');
    expect(readCardLayout(scope)).toBeUndefined();
    expect(writeCardLayout(scope, layout(['p:list'], ['p:done'], {'p:list': 'large'}))).toBe(true);
    expect(readCardLayout(scope)).toEqual(layout(['p:list'], ['p:done'], {'p:list': 'large'}));
    expect(readCardLayout({...scope, memberId: 'usr.2'})).toBeUndefined();
    expect(readCardLayout({...scope, appId: 'p.x:sales'})).toBeUndefined();
    expect(readCardLayout({...scope, workspaceId: 'ws 2'})).toBeUndefined();
    expect(writeCardLayout(scope, undefined)).toBe(true);
    expect(readCardLayout(scope)).toBeUndefined();
  });

  it('means no preference when storage throws or holds something malformed', () => {
    window.localStorage.setItem(cardLayoutKey(scope), '{"order":[');
    expect(readCardLayout(scope)).toBeUndefined();
    const throwing = {getItem: () => { throw new Error('denied'); }, setItem: () => { throw new Error('quota'); }, removeItem: () => { throw new Error('denied'); }};
    vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => throwing as unknown as Storage);
    expect(readCardLayout(scope)).toBeUndefined();
    expect(writeCardLayout(scope, layout([]))).toBe(false);
    expect(writeCardLayout(scope, undefined)).toBe(false);
    // Storage that cannot even be reached.
    vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('blocked'); });
    expect(readCardLayout(scope)).toBeUndefined();
    expect(writeCardLayout(scope, layout([]))).toBe(false);
  });
});
