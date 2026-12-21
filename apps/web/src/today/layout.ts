// A member's own arrangement of an app's Today (ADR 0048 §5, §6): the order
// of its widgets, the size of each and the ones they hid. It never adds a
// widget: only the cards the app offers the member are ever shown, so an id
// kept for a card that is no longer offered is ignored, and a newly offered
// card appears at the end, shown, at its default size. `next` cards stay
// first, in the app's order, but may be hidden and resized.
//
// The arrangement is kept in the workspace where the host serves it
// (`layoutStore.ts`); this device's storage holds it where it does not, and
// is read back as untrusted data: any storage failure, or anything that is
// not the documented shape, means "no preference".

import {orderCards} from './format';

/** Where this device keeps a member's arrangement of an app's cards. */
export type CardLayoutScope = {workspaceId: string; memberId: string; appId: string};

/** How much room a widget takes: one column, two columns, or two columns at double height. */
export type WidgetSize = 'small' | 'medium' | 'large';
export const widgetSizes: readonly WidgetSize[] = ['small', 'medium', 'large'];

/** A member's arrangement: card ids in their order, the ids hidden, and the sizes they chose. */
export type CardLayout = {order: string[]; hidden: string[]; sizes: Record<string, WidgetSize>};

/** The most ids read from storage per list, as the workspace keeps (`MAX_LAYOUT_WIDGETS`). */
export const MAX_STORED_CARD_IDS = 30;
/** The longest card id read from storage. */
export const MAX_STORED_CARD_ID = 200;

/** A card's size before the member chooses one: a count is small, everything else medium. */
export function defaultWidgetSize(presentation: string): WidgetSize {
  return presentation === 'count' ? 'small' : 'medium';
}

export const isWidgetSize = (value: unknown): value is WidgetSize => typeof value === 'string' && (widgetSizes as readonly string[]).includes(value);

/** The storage key of an app's arrangement, beside the member's app choices. */
export function cardLayoutKey(scope: CardLayoutScope): string {
  return `limiara.today.layout.${[scope.workspaceId, scope.memberId, scope.appId].map(encodeURIComponent).join('.')}`;
}

const isCardId = (id: unknown): id is string => typeof id === 'string' && id.length > 0 && id.length <= MAX_STORED_CARD_ID;

/** A list of card ids as stored, or `undefined` when it is not one. */
function idList(value: unknown): string[] | undefined {
  if (!Array.isArray(value) || value.length > MAX_STORED_CARD_IDS) return undefined;
  if (!value.every(isCardId)) return undefined;
  return [...new Set(value as string[])];
}

/** Sizes as stored: unknown ids and sizes are dropped, never the whole arrangement. */
function sizeMap(value: unknown): Record<string, WidgetSize> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return {};
  const sizes: Record<string, WidgetSize> = {};
  for (const [id, size] of Object.entries(value).slice(0, MAX_STORED_CARD_IDS)) {
    if (isCardId(id) && isWidgetSize(size)) sizes[id] = size;
  }
  return sizes;
}

/** Reads a stored arrangement; anything unexpected is no preference. One kept before sizes existed reads with none. */
export function parseCardLayout(text: string | null): CardLayout | undefined {
  if (text === null || text.length > 16_384) return undefined;
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return undefined;
  const {order, hidden, sizes} = value as {order?: unknown; hidden?: unknown; sizes?: unknown};
  const orderIds = idList(order);
  const hiddenIds = idList(hidden);
  if (!orderIds || !hiddenIds) return undefined;
  return {order: orderIds, hidden: hiddenIds, sizes: sizeMap(sizes)};
}

/** The member's arrangement of an app's cards on this device, if any. */
export function readCardLayout(scope: CardLayoutScope): CardLayout | undefined {
  try {
    return parseCardLayout(window.localStorage.getItem(cardLayoutKey(scope)));
  } catch {
    return undefined;
  }
}

/** Keeps an arrangement on this device; `undefined` forgets it, back to the app's order. Returns whether it was kept. */
export function writeCardLayout(scope: CardLayoutScope, layout: CardLayout | undefined): boolean {
  try {
    const key = cardLayoutKey(scope);
    if (layout === undefined) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify({order: layout.order, hidden: layout.hidden, sizes: layout.sizes}));
    return true;
  } catch {
    return false;
  }
}

/** A card as Today arranges it. */
export type ArrangedCard<Card> = {card: Card; hidden: boolean; pinned: boolean; size: WidgetSize};

/**
 * The app's cards in the member's arrangement: `next` cards first, pinned,
 * in the app's order; then the others in the stored order, followed by any
 * the stored order does not name, in the app's order. Only `cards` are ever
 * returned: stored ids of cards no longer offered are ignored.
 */
export function arrangeCards<Card extends {id: string; presentation: string}>(cards: readonly Card[], layout: CardLayout | undefined): ArrangedCard<Card>[] {
  const ordered = orderCards(cards);
  const hidden = new Set(layout?.hidden ?? []);
  const sizes = layout?.sizes ?? {};
  const pinned = ordered.filter(card => card.presentation === 'next');
  const movable = ordered.filter(card => card.presentation !== 'next');
  const byId = new Map(movable.map(card => [card.id, card]));
  const placed: Card[] = [];
  for (const id of layout?.order ?? []) {
    const card = byId.get(id);
    if (card) { placed.push(card); byId.delete(id); }
  }
  const rest = movable.filter(card => byId.has(card.id));
  const arranged = (card: Card, isPinned: boolean): ArrangedCard<Card> => ({card, hidden: hidden.has(card.id), pinned: isPinned, size: sizes[card.id] ?? defaultWidgetSize(card.presentation)});
  return [...pinned.map(card => arranged(card, true)), ...[...placed, ...rest].map(card => arranged(card, false))];
}

/** The arrangement an arranged list stands for, holding only the cards offered now. */
export function layoutOf<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[]): CardLayout {
  return {
    order: arranged.filter(item => !item.pinned).map(item => item.card.id),
    hidden: arranged.filter(item => item.hidden).map(item => item.card.id),
    sizes: Object.fromEntries(arranged.map(item => [item.card.id, item.size])),
  };
}

/** The cards that can move: shown and not pinned, in their order. */
export function movableCards<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[]): ArrangedCard<Card>[] {
  return arranged.filter(item => !item.pinned && !item.hidden);
}

/**
 * Moves a shown card one place up (-1) or down (+1) among the shown cards
 * that are not pinned, passing over hidden ones; a pinned or hidden card,
 * or a move past either end, changes nothing.
 */
export function moveCard<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, step: -1 | 1): ArrangedCard<Card>[] {
  const movable = movableCards(arranged);
  const position = movable.findIndex(item => item.card.id === id);
  if (position < 0) return [...arranged];
  return moveCardTo(arranged, id, position + step);
}

/**
 * Moves a shown, unpinned card to `position` among the shown, unpinned
 * cards (0 is first), as a drop does. Hidden cards keep their places
 * relative to the cards around them; a position out of range changes
 * nothing.
 */
export function moveCardTo<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, position: number): ArrangedCard<Card>[] {
  const movable = movableCards(arranged);
  const from = movable.findIndex(item => item.card.id === id);
  if (from < 0 || position < 0 || position >= movable.length || position === from) return [...arranged];
  const item = movable[from];
  if (!item) return [...arranged];
  const without = arranged.filter(candidate => candidate !== item);
  const remaining = movable.filter(candidate => candidate !== item);
  // Insert before the card that will follow it, or after the last one.
  const following = remaining[position];
  const anchor = following ? without.indexOf(following) : without.indexOf(remaining[remaining.length - 1] as ArrangedCard<Card>) + 1;
  return [...without.slice(0, anchor), item, ...without.slice(anchor)];
}

/** Shows or hides one card. */
export function setCardHidden<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, hidden: boolean): ArrangedCard<Card>[] {
  return arranged.map(item => (item.card.id === id ? {...item, hidden} : item));
}

/** Gives one card a size. */
export function setCardSize<Card extends {id: string}>(arranged: readonly ArrangedCard<Card>[], id: string, size: WidgetSize): ArrangedCard<Card>[] {
  return arranged.map(item => (item.card.id === id ? {...item, size} : item));
}

/** A widget's box on the screen, in reading order. */
export type WidgetRect = {left: number; top: number; width: number; height: number};

/**
 * Where a dragged widget lands among the others, from the pointer and the
 * other widgets' boxes in their order (ADR 0048 §6): before the first one
 * the pointer is above, or level with and before the middle of. Past every
 * box, it goes last.
 */
export function insertionIndex(point: {x: number; y: number}, rects: readonly WidgetRect[]): number {
  for (let index = 0; index < rects.length; index += 1) {
    const rect = rects[index];
    if (!rect) continue;
    if (point.y < rect.top) return index;
    const level = point.y <= rect.top + rect.height;
    if (level && point.x < rect.left + rect.width / 2) return index;
  }
  return rects.length;
}
