// @vitest-environment happy-dom
import {afterEach, describe, expect, it, vi} from 'vitest';
import {arrangeCards, cardLayoutKey, layoutOf, moveCard, parseCardLayout, readCardLayout, setCardHidden, writeCardLayout, MAX_STORED_CARD_IDS} from './layout';

const card = (id: string, presentation = 'count') => ({id, presentation});
const ids = (arranged: {card: {id: string}; hidden: boolean; pinned: boolean}[]) => arranged.map(item => `${item.card.id}${item.hidden ? ' (hidden)' : ''}${item.pinned ? ' (pinned)' : ''}`);
const scope = {workspaceId: 'ws 1', memberId: 'usr.1', appId: 'p.x:jobs'};
const offered = [card('p:done'), card('p:list', 'list'), card('p:next', 'next'), card('p:report', 'report')];

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
});

describe('a member\'s arrangement of Today', () => {
  it('keeps the app\'s order, next first, without a preference', () => {
    expect(ids(arrangeCards(offered, undefined))).toEqual(['p:next (pinned)', 'p:done', 'p:list', 'p:report']);
  });

  it('follows the stored order and hides what the member hid, next pinned first but hideable', () => {
    const arranged = arrangeCards(offered, {order: ['p:report', 'p:done', 'p:list'], hidden: ['p:list', 'p:next']});
    expect(ids(arranged)).toEqual(['p:next (hidden) (pinned)', 'p:report', 'p:done', 'p:list (hidden)']);
    // A stored order naming next does not move it.
    expect(ids(arrangeCards(offered, {order: ['p:done', 'p:next'], hidden: []}))[0]).toBe('p:next (pinned)');
  });

  it('ignores stored ids of cards no longer offered, and adds newly offered cards at the end, shown', () => {
    const arranged = arrangeCards(offered, {order: ['p:gone', 'p:list', 'p:done'], hidden: ['p:gone', 'p:other']});
    expect(ids(arranged)).toEqual(['p:next (pinned)', 'p:list', 'p:done', 'p:report']);
    // Only offered cards are ever returned, whatever is stored.
    expect(arrangeCards([], {order: ['p:done'], hidden: []})).toEqual([]);
  });

  it('moves cards up and down among the unpinned ones, and never past the ends or the pinned card', () => {
    const arranged = arrangeCards(offered, undefined);
    expect(ids(moveCard(arranged, 'p:list', -1))).toEqual(['p:next (pinned)', 'p:list', 'p:done', 'p:report']);
    expect(ids(moveCard(arranged, 'p:list', 1))).toEqual(['p:next (pinned)', 'p:done', 'p:report', 'p:list']);
    expect(ids(moveCard(arranged, 'p:done', -1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:report', 1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:next', 1))).toEqual(ids(arranged));
    expect(ids(moveCard(arranged, 'p:missing', 1))).toEqual(ids(arranged));
    const hidden = setCardHidden(arranged, 'p:done', true);
    expect(layoutOf(moveCard(hidden, 'p:report', -1))).toEqual({order: ['p:done', 'p:report', 'p:list'], hidden: ['p:done']});
  });

  it('reads only a stored object of two bounded lists of ids', () => {
    expect(parseCardLayout(JSON.stringify({order: ['a', 'b', 'a'], hidden: ['b']}))).toEqual({order: ['a', 'b'], hidden: ['b']});
    for (const text of [null, '', 'not json', '[]', '["a"]', 'null', '3', '{}', '{"order":["a"]}', '{"order":"a","hidden":[]}', '{"order":[1],"hidden":[]}', '{"order":[""],"hidden":[]}', JSON.stringify({order: ['x'.repeat(201)], hidden: []}), JSON.stringify({order: Array.from({length: MAX_STORED_CARD_IDS + 1}, (_, index) => `c${index}`), hidden: []}), JSON.stringify({order: [], hidden: [], pad: 'x'.repeat(20_000)})]) {
      expect(parseCardLayout(text), String(text).slice(0, 40)).toBeUndefined();
    }
  });

  it('is kept per workspace, member and app, and forgotten on reset', () => {
    expect(cardLayoutKey(scope)).toBe('limiara.today.layout.ws%201.usr.1.p.x%3Ajobs');
    expect(readCardLayout(scope)).toBeUndefined();
    expect(writeCardLayout(scope, {order: ['p:list'], hidden: ['p:done']})).toBe(true);
    expect(readCardLayout(scope)).toEqual({order: ['p:list'], hidden: ['p:done']});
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
    expect(writeCardLayout(scope, {order: [], hidden: []})).toBe(false);
    expect(writeCardLayout(scope, undefined)).toBe(false);
    // Storage that cannot even be reached.
    vi.spyOn(window, 'localStorage', 'get').mockImplementation(() => { throw new Error('blocked'); });
    expect(readCardLayout(scope)).toBeUndefined();
    expect(writeCardLayout(scope, {order: [], hidden: []})).toBe(false);
  });
});
