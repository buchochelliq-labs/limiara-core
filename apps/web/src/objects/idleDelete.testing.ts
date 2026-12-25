import type {SectionDelete} from './AskedDelete';

/** A deletion nobody asked for, for a test that draws one section without its page. */
export const idleDelete = <Item,>(kind: SectionDelete<Item>['kind']): SectionDelete<Item> => ({
  kind, run: null, ask: () => undefined, view: null, owed: {current: null},
  outcome: null, revision: 0, unseen: {current: false}, clear: () => undefined,
});
