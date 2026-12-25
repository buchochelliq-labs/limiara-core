// @vitest-environment happy-dom
import {afterEach, describe, expect, it} from 'vitest';
import {homeTabId, moveTab, readTabChoice, swapInTab, tabAreas, tabLayout, tabPreferenceKey, writeTabChoice, type TabArea} from './tabLayout';

const area = (id: string): TabArea => ({id, label: id, route: `/o/${id}`});
const home: TabArea = {id: homeTabId, label: 'Today', route: '/'};
const ids = (list: readonly TabArea[]) => list.map(item => item.id);
const seven = [home, ...['a', 'b', 'c', 'd', 'e', 'f'].map(area)];

afterEach(() => window.localStorage.clear());

describe('the tab bar order', () => {
  it('takes home and the first three areas by default, and leaves the rest for More', () => {
    const layout = tabLayout(seven);
    expect(ids(layout.tabs)).toEqual([homeTabId, 'a', 'b', 'c']);
    expect(ids(layout.rest)).toEqual(['d', 'e', 'f']);
    expect(layout.more).toBe(true);
  });

  it('uses the stored choice, in its order', () => {
    const layout = tabLayout(seven, ['e', homeTabId, 'b', 'a']);
    expect(ids(layout.tabs)).toEqual(['e', homeTabId, 'b', 'a']);
    expect(ids(layout.rest)).toEqual(['c', 'd', 'f']);
  });

  it('ignores stored ids that no longer exist and tops up from the default order', () => {
    const layout = tabLayout(seven, ['gone', 'f', 'f', 'also-gone']);
    expect(ids(layout.tabs)).toEqual(['f', homeTabId, 'a', 'b']);
  });

  it('holds at most four areas', () => {
    expect(tabLayout(seven, ['a', 'b', 'c', 'd', 'e']).tabs).toHaveLength(4);
  });

  it('keeps the order a member gave the bar when the app gains areas', () => {
    // All five fitted, in their order; two more arrive, and what no longer fits is in More.
    const layout = tabLayout(seven, [homeTabId, 'd', 'a', 'b', 'c']);
    expect(ids(layout.tabs)).toEqual([homeTabId, 'd', 'a', 'b']);
    expect(ids(layout.rest)).toEqual(['c', 'e', 'f']);
  });

  it('shows every area and no More when four areas or fewer follow home', () => {
    const five = seven.slice(0, 5);
    expect(tabLayout(five)).toEqual({tabs: five, rest: [], more: false});
    expect(ids(tabLayout(five, ['d']).tabs)).toEqual(['d', homeTabId, 'a', 'b', 'c']);
    expect(tabLayout(seven.slice(0, 3)).more).toBe(false);
  });

  it('moves and swaps areas', () => {
    expect(moveTab(['a', 'b', 'c'], 0, 2)).toEqual(['b', 'c', 'a']);
    expect(moveTab(['a', 'b', 'c'], 0, 5)).toEqual(['a', 'b', 'c']);
    expect(swapInTab(['a', 'b', 'c', 'd'], 'e')).toEqual(['a', 'b', 'c', 'e']);
    expect(swapInTab(['a', 'b'], 'e')).toEqual(['a', 'b', 'e']);
  });

  it('builds the areas from the contributed items, with the feature icon the navigation names', () => {
    const areas = tabAreas(home, [{id: 'x', label: 'Jobs', route: '/o/jobs?view=board', icon: 'cube'}], [{id: 'objects.jobs', label: 'Jobs', route: '/o/jobs', icon: 'jobs'}]);
    expect(areas).toEqual([home, {id: 'x', label: 'Jobs', route: '/o/jobs?view=board', icon: 'jobs'}]);
  });
});

describe('the stored tab choice', () => {
  it('is kept per workspace and app, and survives unreadable values', () => {
    expect(writeTabChoice({workspaceId: 'w1', appId: 'sales'}, ['a', 'b'])).toBe(true);
    expect(readTabChoice({workspaceId: 'w1', appId: 'sales'})).toEqual(['a', 'b']);
    expect(readTabChoice({workspaceId: 'w2', appId: 'sales'})).toBeUndefined();
    window.localStorage.setItem(tabPreferenceKey({workspaceId: 'w3'}), '{not json');
    expect(readTabChoice({workspaceId: 'w3'})).toBeUndefined();
    window.localStorage.setItem(tabPreferenceKey({workspaceId: 'w4'}), '["a", 3, "b"]');
    expect(readTabChoice({workspaceId: 'w4'})).toEqual(['a', 'b']);
  });
});
