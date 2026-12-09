// A member's own arrangement of an app's Today cards (ADR 0041 §5, ADR 0011's
// personal layer): the order of the cards and which are hidden, kept on this
// device per workspace, member and app. It never adds a card: only the cards
// the app offers the member are ever shown, so an id kept for a card that is
// no longer offered is ignored, and a newly offered card appears at the end,
// shown. `next` cards stay first, in the app's order, but may be hidden.
//
// What is stored is a convenience, read back as untrusted data: any storage
// failure, or anything that is not the documented shape, means "no
// preference". Syncing it across devices is on the roadmap.

import {orderCards} from './format';

/** Where this device keeps a member's arrangement of an app's cards. */
export type CardLayoutScope = {workspaceId: string; memberId: string; appId: string};

/** A member's arrangement: card ids in their order, and the ids hidden. */
export type CardLayout = {order: string[]; hidden: string[]};

/** The most ids read from storage per list: an app lists at most eight cards, so anything longer is not ours. */
export const MAX_STORED_CARD_IDS = 32;
/** The longest card id read from storage. */
export const MAX_STORED_CARD_ID = 200;

/** The storage key of an app's arrangement, beside the member's app choices. */
export function cardLayoutKey(scope: CardLayoutScope): string {
  return `limiara.today.layout.${[scope.workspaceId, scope.memberId, scope.appId].map(encodeURIComponent).join('.')}`;
}

/** A list of card ids as stored, or `undefined` when it is not one. */
function idList(value: unknown): string[] | undefined {
  if (!Array.isArray(value) || value.length > MAX_STORED_CARD_IDS) return undefined;
  if (!value.every(id => typeof id === 'string' && id.length > 0 && id.length <= MAX_STORED_CARD_ID)) return undefined;
  return [...new Set(value as string[])];
}

/** Reads a stored arrangement; anything unexpected is no preference. */
export function parseCardLayout(text: string | null): CardLayout | undefined {
  if (text === null || text.length > 16_384) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  const {order, hidden} = value as {order?: unknown; hidden?: unknown};
  const orderIds = idList(order);
  const hiddenIds = idList(hidden);
  if (!orderIds || !hiddenIds) return undefined;
  return {order: orderIds, hidden: hiddenIds};
}

/** The member's arrangement of an app's cards on this device, if any. */
export function readCardLayout(scope: CardLayoutScope): CardLayout | undefined {
  try {
    return parseCardLayout(window.localStorage.getItem(cardLayoutKey(scope)));
  } catch {
    return undefined;
  }
}

/** Keeps an arrangement; `undefined` forgets it, back to the app's order. Returns whether it was kept. */
export function writeCardLayout(scope: CardLayoutScope, layout: CardLayout | undefined): boolean {
  try {
    const key = cardLayoutKey(scope);
    if (layout === undefined) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify({order: layout.order, hidden: layout.hidden}));
    return true;
  } catch {
    return false;
  }
}

/** A card as Today arranges it. */
export type ArrangedCard<Card> = {card: Card; hidden: boolean; pinned: boolean};

/**
 * The app's cards in the member's arrangement: `next` cards first, pinned,
 * in the app's order; then the others in the stored order, followed by any
 * the stored order does not name, in the app's order. Only `cards` are ever
 * returned: stored ids of cards no longer offered are ignored.
 */
export function arrangeCards<Card extends {id: string; presentation: string}>(cards: readonly Card[], layout: CardLayout | undefined): ArrangedCard<Card>[] {
  const ordered = orderCards(cards);
  const hidden = new Set(layout?.hidden ?? []);
  const pinned = ordered.filter(card => card.presentation === 'next');
  const movable = ordered.filter(card => card.presentation !== 'next');
  const byId = new Map(movable.map(card => [card.id, card]));
  const placed: Card[] = [];
  for (const id of layout?.order ?? []) {
    const card = byId.get(id);
    if (card) { placed.push(card); byId.delete(id); }
  }
  const rest = movable.filter(card => byId.has(card.id));
  return [
    ...pinned.map(card => ({card, hidden: hidden.has(card.id), pinned: true})),
    ...[...placed, ...rest].map(card => ({card, hidden: hidden.has(card.id), pinned: false})),
  ];
}

/** The arrangement an arranged list stands for, holding only the cards offered now. */
export function layoutOf<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[]): CardLayout {
  return {
    order: arranged.filter(item => !item.pinned).map(item => item.card.id),
    hidden: arranged.filter(item => item.hidden).map(item => item.card.id),
  };
}

/** Moves a card one place up (-1) or down (+1) among the cards that are not pinned; a pinned card, or a move past either end, changes nothing. */
export function moveCard<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, step: -1 | 1): ArrangedCard<Card>[] {
  const index = arranged.findIndex(item => item.card.id === id);
  const target = index + step;
  const item = arranged[index];
  const other = arranged[target];
  if (!item || !other || item.pinned || other.pinned) return [...arranged];
  const next = [...arranged];
  next[index] = other;
  next[target] = item;
  return next;
}

/** Shows or hides one card. */
export function setCardHidden<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, hidden: boolean): ArrangedCard<Card>[] {
  return arranged.map(item => (item.card.id === id ? {...item, hidden} : item));
}
