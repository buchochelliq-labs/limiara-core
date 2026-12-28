import {arrivalStartedEvent} from '../device/arrival';
import React, {useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {ArrowDown, ArrowsOutCardinal, ArrowUp, CaretDown, CaretUp, ChatText, CheckCircle, Circle, Equals, LockSimple, MapPin, MapTrifold, Minus, PencilSimple, Phone, Plus, PushPin, SpinnerGap, SquaresFour, Trash, UsersThree} from '@phosphor-icons/react';
import {Button, Modal, Select, Skeleton} from '../components/ui';
import {quote, useLanguage, useT, type MessageId} from '../i18n';
import {DirectionsLink, useDirections} from '../objects/Directions';
import {addressLines, mapsDirectionsUrl, mapsWebUrl, readAddress} from '../objects/address';
import type {DeviceMapClient} from '../device/map';
import {DeviceMapContext} from '../device/mapContext';
import {ObjectsApiError, type ObjectDescription, type ObjectSummary, type Report, type ValidationIssue} from '../objects/api';
import {telHref} from '../objects/callTarget';
import {fieldIssueMessage, issueMessage} from '../objects/issues';
import {messageNotices, PreparedMessageNotice, useMessagesOpen, usePreparedMessage, type PreparedMessages, type PrepareMessage} from '../objects/PreparedMessage';
import {routeObject} from '../shell/apps';
import {formatCell} from '../objects/QueryConsole';
import {ReportChartView} from '../objects/Reports';
import {personalWidgetId, workspaceCardReport} from '../shell/data';
import type {AppCardContribution} from '../shell/types';
import {DashboardCardsError, WorkspaceCardError, type CardAction, type CardChecklist, type CardCompare, type CardJourney, type DashboardCardsClient, type WorkspaceCardFailure, type WorkspaceCardsClient} from './api';
import {countTrend, prepareCard, standardFieldName, type CardLookups, type ShownCard, type ShownRecord} from './format';
import {arrangeCards, insertionIndex, layoutOf, movableCards, moveCard, moveCardTo, readCardLayout, setCardHidden, setCardSize, widgetSizes, type ArrangedCard, type CardLayout, type CardLayoutScope, type WidgetRect} from './layout';
import {createDashboardLayoutClient, createLayoutPersistence, type DashboardLayoutClient} from './layoutStore';
import {useAppearance} from '../themes/AppearanceProvider';
import {HeroOrnament} from '../themes/ornaments';
import {Journey, JourneyOpener} from './Journey';
import {TodayMap} from './TodayMap';
import {arrives, waysOf, type Ways} from './ways';
import {WidgetBuilder} from './WidgetBuilder';
import {MAX_PERSONAL_WIDGETS, WidgetError, type PersonalWidget, type PersonalWidgetInput, type PersonalWidgetsClient, type WidgetFailure} from './widgets';
import {unansweredOf, type Unanswered} from './unanswered';
import './today.css';

type Navigate = (route: string) => void;

/** The most saved reports a workspace may add to one app (`MAX_APP_REPORT_CARDS`). */
export const MAX_WORKSPACE_CARDS = 10;

/**
 * What a member who manages reports needs to add saved reports to the app's
 * Today for the whole workspace, or take them off (ADR 0041 §5). The shell
 * offers it only on the server, to members holding `reports.manage`.
 */
export type WorkspaceCardsManagement = {
  appId: string;
  client: WorkspaceCardsClient;
  /** The saved reports the member sees. */
  reports: (signal?: AbortSignal) => Promise<Report[]>;
  /** Called after a change, so the shell reads the app's cards again. */
  onChanged: () => void;
};

/**
 * What a member needs to make widgets of their own on the app's Today
 * (ADR 0048 §4, §5): only they see and change them.
 */
export type PersonalWidgetsManagement = {
  appId: string;
  client: PersonalWidgetsClient;
  /** The objects the member can read, to build a widget from. */
  objects: (signal?: AbortSignal) => Promise<ObjectSummary[]>;
  /** Called after a change, so the shell reads the app's cards again. */
  onChanged: () => void;
};

export type TodayCardsProps = {
  /** The app's cards, as the host offered them, in the app's order. */
  cards: readonly AppCardContribution[];
  client: DashboardCardsClient;
  /** Reads an object's describe, for field labels and formats; failures fall back to the value's shape. */
  describe: (apiName: string, signal?: AbortSignal) => Promise<ObjectDescription>;
  /** A member's name from the users directory, when the shell can resolve it. */
  userName: (id: string) => Promise<string | undefined>;
  onNavigate: Navigate;
  /**
   * Whose arrangement this is: the workspace, member and app. Without it,
   * the cards keep the app's order and sizes and cannot be arranged.
   */
  layoutScope?: CardLayoutScope;
  /**
   * Where the arrangement is kept; the workspace's route by default
   * (ADR 0048 §5), with this device's storage where the host does not
   * serve it.
   */
  layouts?: DashboardLayoutClient;
  /** Adding and removing the workspace's cards, for those who may; arranging needs a layout scope. */
  manage?: WorkspaceCardsManagement;
  /** Making, changing and deleting the member's own widgets. */
  widgets?: PersonalWidgetsManagement;
};

/** A link inside the shell: navigates in place, with a real address for a new tab. */
function ShellLink({route, onNavigate, children, className}: {route: string; onNavigate: Navigate; children: React.ReactNode; className?: string}) {
  return <a href={route} className={className} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) return;
    event.preventDefault();
    onNavigate(route);
  }}>{children}</a>;
}

/** How long a touch is held on a widget to start arranging (ADR 0048 §6). */
export const LONG_PRESS_MS = 500;
/** How long a touch is held on a widget, while arranging, before it lifts to drag. */
export const DRAG_HOLD_MS = 150;
/** How far a pointer may wander before a press counts as a scroll instead. */
const MOVE_TOLERANCE = 10;
/** How far a mouse moves a widget before it lifts. */
const MOUSE_DRAG_START = 4;

type Draft = {layout: CardLayout | undefined};

type Press = {
  id: string;
  pointerId: number;
  mouse: boolean;
  startX: number;
  startY: number;
  rect: DOMRect;
  /** A long press started arranging, or a hold lifted the widget: moving now drags. */
  held: boolean;
  /** Arranging had already started when the press began. */
  arranging: boolean;
  timer?: ReturnType<typeof setTimeout>;
};

type Drag = {
  id: string;
  x: number;
  y: number;
  /** Where in the widget it was picked up. */
  dx: number;
  dy: number;
  width: number;
  height: number;
  /** Where it lands among the movable widgets other than itself. */
  over: number;
  /** The other movable widgets' boxes when it lifted, in page coordinates. */
  rects: WidgetRect[];
};

const sameLayout = (a: CardLayout | undefined, b: CardLayout | undefined) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/**
 * The widgets of an app's Today (ADR 0041 §5, ADR 0048): a `next` card
 * first, then the others in the app's order, or in the member's own order
 * and sizes with the ones they removed left out. Each loads on its own; a
 * card the member may not use, or that no longer exists, is left out.
 *
 * Arranging works like the phone's home screen (ADR 0048 §6): touch and
 * hold a widget, or choose Edit widgets, and every widget jiggles. Each has
 * a remove button, can be dragged, and when chosen shows its sizes and Move
 * up and Move down, so arranging never needs dragging. Done keeps the new
 * arrangement in the workspace; Cancel or Escape leaves it as it was.
 */
export function TodayCards({cards, client, describe, userName, onNavigate, layoutScope, layouts, manage, widgets}: TodayCardsProps) {
  const t = useT();
  const scopeKey = layoutScope ? JSON.stringify([layoutScope.workspaceId, layoutScope.memberId, layoutScope.appId]) : '';
  const [saved, setSaved] = useState<CardLayout | undefined>(() => (layoutScope ? readCardLayout(layoutScope) : undefined));
  const [draft, setDraft] = useState<Draft | null>(null);
  /**
   * The saved arrangement has been read, or could not be and the device's
   * copy stands in. Until then arranging cannot start: it would start from
   * the device's copy, and Done would write that over the workspace's.
   */
  const [loaded, setLoaded] = useState(false);
  const [selected, setSelected] = useState<string | undefined>();
  const [sheetOpen, setSheetOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);
  const [announcement, setAnnouncement] = useState('');
  const [drag, setDrag] = useState<Drag | null>(null);
  const [focus, setFocus] = useState<{id: string; step: -1 | 1} | undefined>();
  const editButtonRef = useRef<HTMLButtonElement>(null);
  const addButtonRef = useRef<HTMLButtonElement>(null);
  const boardRef = useRef<HTMLOListElement>(null);
  const startedFrom = useRef<CardLayout | undefined>(undefined);
  const hintId = useId();
  const pinnedId = useId();
  const editing = draft !== null;
  // The scope is compared by value: a new object for the same scope changes nothing.
  const persistence = useMemo(() => (layoutScope ? createLayoutPersistence(layoutScope, layouts ?? createDashboardLayoutClient(layoutScope.workspaceId)) : undefined), [scopeKey, layouts]);
  const unanswered = useMemo<Unanswered>(() => (layoutScope ? unansweredOf(layoutScope.workspaceId, layoutScope.memberId) : new Map()), [scopeKey]);
  const wayMemory = useMemo<Ways>(() => (layoutScope ? waysOf(layoutScope.workspaceId, layoutScope.memberId) : new Map()), [scopeKey]);
  const editingRef = useRef(editing);
  editingRef.current = editing;
  useEffect(() => {
    setSaved(layoutScope ? readCardLayout(layoutScope) : undefined);
    setDraft(null);
    setSelected(undefined);
    setLoaded(false);
    if (!persistence) return;
    const controller = new AbortController();
    persistence.load(controller.signal)
      .then(({layout}) => { if (!controller.signal.aborted) { setSaved(layout); setLoaded(true); } })
      // The device's copy, already shown, stays, and arranging starts from it.
      .catch(() => { if (!controller.signal.aborted) setLoaded(true); });
    return () => controller.abort();
  }, [persistence]);
  /**
   * Cards that answered 404: the member may not use them, or they no longer
   * exist. Their widgets are left out entirely, but their places stay in
   * the arrangement, for when they can be shown again. They are asked
   * again when the cards or the client change.
   */
  const [missing, setMissing] = useState<ReadonlySet<string>>(() => new Set());
  const cardIds = cards.map(item => item.id).join('\n');
  useEffect(() => { setMissing(current => (current.size === 0 ? current : new Set())); }, [cardIds, client]);
  /** Bumped when the member saves a change to a widget of their own, whose card id stays the same. */
  const [personalRevision, setPersonalRevision] = useState(0);
  const onPersonalSaved = useCallback(() => setPersonalRevision(value => value + 1), []);
  const onMissing = useCallback((id: string) => setMissing(current => (current.has(id) ? current : new Set([...current, id]))), []);
  const stored = useMemo(() => arrangeCards(cards, draft ? draft.layout : saved), [cards, draft, saved]);
  // What is shown and moved: the arrangement with the unavailable cards
  // counted as removed, so moves and positions pass over them.
  const arranged = useMemo(() => (missing.size === 0 ? stored : stored.map(item => (missing.has(item.card.id) && !item.hidden ? {...item, hidden: true} : item))), [stored, missing]);
  // One describe and one name lookup per object and member for the whole page.
  const lookups = useMemo<CardLookups>(() => {
    const describes = new Map<string, Promise<ObjectDescription | null>>();
    const names = new Map<string, Promise<string | undefined>>();
    return {
      describe(apiName) {
        let found = describes.get(apiName);
        if (!found) { found = describe(apiName).catch(() => null); describes.set(apiName, found); }
        return found;
      },
      userName(id) {
        let found = names.get(id);
        if (!found) { found = userName(id).catch(() => undefined); names.set(id, found); }
        return found;
      },
    };
  }, [describe, userName]);

  const shown = arranged.filter(item => !item.hidden);
  const movable = movableCards(arranged);
  const canArrange = persistence !== undefined;
  const canStart = canArrange && loaded;

  const startEditing = useCallback((select?: string, fromKeyboard = false) => {
    if (!loaded) return;
    const current = layoutOf(arrangeCards(cards, saved));
    startedFrom.current = current;
    setDraft({layout: current});
    setSelected(select);
    setSaveFailed(false);
    setAnnouncement(t('today.edit.started'));
    if (fromKeyboard) requestAnimationFrame(() => addButtonRef.current?.focus());
  }, [cards, saved, loaded, t]);

  const change = (next: ArrangedCard<AppCardContribution>[] | undefined, message: string) => {
    // An unavailable card keeps whether it was removed, not the stand-in above.
    const kept = new Map(stored.map(item => [item.card.id, item.hidden]));
    const restored = next?.map(item => (missing.has(item.card.id) ? {...item, hidden: kept.get(item.card.id) ?? false} : item));
    setDraft({layout: restored ? layoutOf(restored) : undefined});
    setSaveFailed(false);
    setAnnouncement(message);
  };

  const finish = (message: string) => {
    setDraft(null);
    setSelected(undefined);
    setDrag(null);
    setSheetOpen(false);
    setSaveFailed(false);
    setAnnouncement(message);
    requestAnimationFrame(() => editButtonRef.current?.focus());
  };

  const done = () => {
    if (!draft || saving || !persistence) return;
    if (draft.layout !== undefined && sameLayout(draft.layout, startedFrom.current)) {
      finish(t('today.edit.cancelled'));
      return;
    }
    setSaving(true);
    const layout = draft.layout;
    persistence.save(layout).then(home => {
      setSaved(layout);
      finish(t(home === 'device' ? 'today.edit.saved_device' : 'today.edit.saved'));
    }).catch(() => {
      setSaveFailed(true);
      setAnnouncement(t('today.edit.not_saved'));
    }).finally(() => setSaving(false));
  };

  const cancel = () => {
    if (!draft || saving) return;
    finish(t('today.edit.cancelled'));
  };

  // Escape leaves arranging without keeping anything, unless a drag or the
  // Add widget sheet takes it first.
  const latest = useRef({cancel, drag, sheetOpen});
  latest.current = {cancel, drag, sheetOpen};
  useEffect(() => {
    if (!editing) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || latest.current.sheetOpen) return;
      event.preventDefault();
      if (latest.current.drag) { setDrag(null); endPress(); return; }
      latest.current.cancel();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [editing]);

  useEffect(() => {
    if (!focus) return;
    // Keep focus on the moved widget: on the same button, or on the other one once it reaches an end.
    const buttons = boardRef.current?.querySelectorAll<HTMLButtonElement>('button[data-step]') ?? [];
    const candidates = Array.from(buttons).filter(button => button.dataset.card === focus.id && !button.disabled);
    (candidates.find(button => button.dataset.step === String(focus.step)) ?? candidates[0])?.focus();
    setFocus(undefined);
  }, [focus]);

  // --- Touch and hold, and dragging -------------------------------------
  const press = useRef<Press | null>(null);
  const dragRef = useRef<Drag | null>(null);
  dragRef.current = drag;
  const arrangedRef = useRef(arranged);
  arrangedRef.current = arranged;
  /** Until when a click is the end of a long press or a drop, not a click of its own. */
  const swallowUntil = useRef(0);
  const listeners = useRef<{move: (event: PointerEvent) => void; up: (event: PointerEvent) => void; cancel: (event: PointerEvent) => void; touch: (event: TouchEvent) => void; scroll: () => void} | null>(null);

  function endPress() {
    const current = press.current;
    if (current?.timer) clearTimeout(current.timer);
    press.current = null;
    const handlers = listeners.current;
    if (handlers) {
      window.removeEventListener('pointermove', handlers.move);
      window.removeEventListener('pointerup', handlers.up);
      window.removeEventListener('pointercancel', handlers.cancel);
      document.removeEventListener('touchmove', handlers.touch);
      window.removeEventListener('scroll', handlers.scroll, true);
      listeners.current = null;
    }
  }
  useEffect(() => endPress, []);

  /** The page boxes of the movable widgets other than `id`, in their order. */
  const otherRects = (id: string): WidgetRect[] => Array.from(boardRef.current?.querySelectorAll<HTMLElement>('li[data-movable="true"]') ?? [])
    .filter(element => element.dataset.widget !== id)
    .map(element => {
      const box = element.getBoundingClientRect();
      return {left: box.left + window.scrollX, top: box.top + window.scrollY, width: box.width, height: box.height};
    });

  const lift = (current: Press, event: PointerEvent) => {
    if (!movableCards(arrangedRef.current).some(item => item.card.id === current.id)) return;
    setSelected(current.id);
    const rects = otherRects(current.id);
    setDrag({
      id: current.id, x: event.clientX, y: event.clientY,
      dx: current.startX - current.rect.left, dy: current.startY - current.rect.top,
      width: current.rect.width, height: current.rect.height,
      over: insertionIndex({x: event.clientX + window.scrollX, y: event.clientY + window.scrollY}, rects), rects,
    });
  };

  const beginPress = (event: React.PointerEvent<HTMLElement>, id: string, arranging: boolean) => {
    if (press.current || (event.pointerType === 'mouse' && event.button !== 0)) return;
    const widget = (event.currentTarget as HTMLElement).closest<HTMLElement>('[data-widget]');
    if (!widget) return;
    const current: Press = {id, pointerId: event.pointerId, mouse: event.pointerType === 'mouse', startX: event.clientX, startY: event.clientY, rect: widget.getBoundingClientRect(), held: false, arranging};
    press.current = current;
    if (!arranging) {
      // Touch and hold to start arranging; a mouse may hold too, or choose Edit widgets.
      current.timer = setTimeout(() => {
        if (press.current !== current) return;
        current.held = true;
        startEditing(id);
      }, LONG_PRESS_MS);
    } else if (!current.mouse) {
      current.timer = setTimeout(() => { if (press.current === current) current.held = true; }, DRAG_HOLD_MS);
    }
    const move = (moved: PointerEvent) => {
      const active = press.current;
      if (!active || moved.pointerId !== active.pointerId) return;
      const live = dragRef.current;
      if (live) {
        const over = insertionIndex({x: moved.clientX + window.scrollX, y: moved.clientY + window.scrollY}, live.rects);
        setDrag({...live, x: moved.clientX, y: moved.clientY, over});
        return;
      }
      const distance = Math.hypot(moved.clientX - active.startX, moved.clientY - active.startY);
      if ((active.held || (active.mouse && active.arranging)) && distance > MOUSE_DRAG_START) lift(active, moved);
      else if (!active.held && distance > MOVE_TOLERANCE) endPress();
    };
    const up = (released: PointerEvent) => {
      const active = press.current;
      if (!active || released.pointerId !== active.pointerId) return;
      const live = dragRef.current;
      if (live || active.held) swallowUntil.current = Date.now() + 600;
      endPress();
      if (!live) return;
      setDrag(null);
      const before = movableCards(arrangedRef.current);
      const item = before.find(candidate => candidate.card.id === live.id);
      if (!item || before.indexOf(item) === live.over) return;
      change(moveCardTo(arrangedRef.current, live.id, live.over), t('today.edit.moved', {card: item.card.label, position: live.over + 1, total: before.length}));
    };
    const cancelled = (lost: PointerEvent) => {
      if (press.current && lost.pointerId === press.current.pointerId) { endPress(); setDrag(null); }
    };
    // A touch that drags must not scroll the page: iOS WebKit scrolls unless the move is cancelled.
    const touch = (moved: TouchEvent) => { if (dragRef.current || press.current?.held) moved.preventDefault(); };
    const scroll = () => { if (!dragRef.current && !press.current?.held) endPress(); };
    listeners.current = {move, up, cancel: cancelled, touch, scroll};
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', cancelled);
    document.addEventListener('touchmove', touch, {passive: false});
    window.addEventListener('scroll', scroll, true);
  };

  /** A long press or a drop is not also a click on what was under it, a link included. */
  const onClickCapture = (event: React.MouseEvent) => {
    if (Date.now() > swallowUntil.current) return;
    swallowUntil.current = 0;
    event.preventDefault();
    event.stopPropagation();
  };

  // With no cards yet, Today still offers Add widget to whoever can add one.
  if (arranged.length === 0 && !(layoutScope && (manage || widgets))) return null;

  const pinnedCount = shown.filter(item => item.pinned).length;
  type Slot = {kind: 'widget'; item: ArrangedCard<AppCardContribution>} | {kind: 'drop'};
  let slots: Slot[] = shown.map(item => ({kind: 'widget' as const, item}));
  if (drag) {
    const others = shown.filter(item => item.card.id !== drag.id);
    const lifted = shown.find(item => item.card.id === drag.id);
    const at = pinnedCount + drag.over;
    slots = [...others.slice(0, at).map(item => ({kind: 'widget' as const, item})), {kind: 'drop'}, ...others.slice(at).map(item => ({kind: 'widget' as const, item})), ...(lifted ? [{kind: 'widget' as const, item: lifted}] : [])];
  }
  const dragged = drag ? shown.find(item => item.card.id === drag.id) : undefined;
  // Add widget offers back only what was removed and can be shown.
  const hidden = arranged.filter(item => item.hidden && !missing.has(item.card.id));

  return <>
    {canArrange && !editing && <div className="today-toolbar">
      <Button ref={editButtonRef} size="small" variant="secondary" disabled={!loaded} aria-busy={!loaded || undefined} onClick={() => startEditing(undefined, true)}>
        <SquaresFour aria-hidden="true" />{t('today.edit.open')}
      </Button>
    </div>}
    {editing && <div className="today-editbar" role="toolbar" aria-label={t('today.edit.board')}>
      <Button ref={addButtonRef} size="small" variant="secondary" onClick={() => setSheetOpen(true)} disabled={saving}>
        <Plus aria-hidden="true" />{t('today.edit.add')}
      </Button>
      <span className="today-editbar__end">
        <Button size="small" variant="secondary" onClick={cancel} disabled={saving}>{t('common.cancel')}</Button>
        <Button size="small" onClick={done} disabled={saving} aria-busy={saving || undefined}>{t('common.done')}</Button>
      </span>
    </div>}
    {editing && <p id={hintId} className="today-edit-hint"><ArrowsOutCardinal aria-hidden="true" />{t('today.edit.hint')}</p>}
    {editing && saveFailed && <p className="today-edit-error" role="alert">{t('today.edit.not_saved')}</p>}
    {arranged.every(item => missing.has(item.card.id)) ? null : shown.length === 0
      ? <p className="today-cards__all-hidden">{t('today.edit.all_hidden')}</p>
      : <ol ref={boardRef}
        className={`today-cards${editing ? ' today-cards--editing' : ''}${drag ? ' today-cards--dragging' : ''}`}
        aria-label={editing ? t('today.edit.board') : undefined}
        aria-describedby={editing ? hintId : undefined}
        onClickCapture={onClickCapture}
        onClick={editing ? event => { if (!event.defaultPrevented && event.target === event.currentTarget) done(); } : undefined}>
        {slots.map((slot, index) => {
          if (slot.kind === 'drop') {
            return <li key="drop" className={`today-widget today-widget--drop today-widget--${dragged?.size ?? 'medium'}`} style={drag ? {minHeight: drag.height} : undefined} aria-hidden="true">
              <span>{t('today.edit.drop')}</span>
            </li>;
          }
          const {item} = slot;
          const id = item.card.id;
          const label = item.card.label;
          const position = movable.findIndex(candidate => candidate.card.id === id);
          const lifted = drag?.id === id;
          const classes = ['today-widget', `today-widget--${item.size}`];
          if (editing) classes.push(index % 2 === 0 ? 'today-widget--wiggle-a' : 'today-widget--wiggle-b');
          if (editing && selected === id) classes.push('today-widget--selected');
          if (lifted) classes.push('today-widget--lifted');
          const style: React.CSSProperties | undefined = lifted && drag ? {left: drag.x - drag.dx, top: drag.y - drag.dy, width: drag.width, height: drag.height} : undefined;
          return <li key={id} className={classes.join(' ')} style={style} data-widget={id} data-movable={!item.pinned && !lifted ? 'true' : undefined}
            onPointerDown={!editing && canStart ? event => beginPress(event, id, false) : undefined}
            onContextMenu={event => { if (press.current) event.preventDefault(); }}>
            <div className="today-widget__card" inert={editing}>
              {item.card.available === false
                ? <UnavailableWidget card={item.card} widgets={widgets} onAnnounce={setAnnouncement} />
                : <TodayCard card={item.card} client={client} lookups={lookups} unanswered={unanswered} memory={wayMemory} onNavigate={onNavigate} onMissing={onMissing} revision={item.card.personal ? personalRevision : 0} />}
            </div>
            {editing && <>
              <button type="button" className="today-widget__select" aria-pressed={selected === id} aria-label={t.accessibleName('today.edit.select', {card: label})}
                aria-describedby={item.pinned ? pinnedId : undefined}
                onPointerDown={event => beginPress(event, id, true)}
                onClick={event => { if (!event.defaultPrevented) setSelected(current => (current === id ? undefined : id)); }} />
              <button type="button" className="today-widget__remove" aria-label={t.accessibleName('today.edit.remove', {card: label})} disabled={saving}
                onClick={() => {
                  change(setCardHidden(arranged, id, true), t('today.edit.removed', {card: label}));
                  if (selected === id) setSelected(undefined);
                  requestAnimationFrame(() => addButtonRef.current?.focus());
                }}>
                <span aria-hidden="true"><Minus weight="bold" /></span>
              </button>
              <div className="today-widget__controls" role="group" aria-label={t.accessibleName('today.edit.select', {card: label})}>
                <span className="today-widget__sizes" role="group" aria-label={t.accessibleName('today.edit.size', {card: label})}>
                  {widgetSizes.map(size => <button key={size} type="button" className="today-widget__size" aria-pressed={item.size === size} aria-label={t.accessibleName('today.edit.size_name', {size})}
                    onClick={() => { setSelected(id); change(setCardSize(arranged, id, size), t('today.edit.sized', {card: label, size})); }}>
                    <span aria-hidden="true">{t('today.edit.size_short', {size})}</span>
                  </button>)}
                </span>
                {item.pinned
                  ? <span className="today-widget__pinned"><PushPin aria-hidden="true" />{t('today.edit.pinned')}</span>
                  : ([-1, 1] as const).map(step => <button key={step} type="button" className="today-widget__move" data-card={id} data-step={step}
                    disabled={step === -1 ? position <= 0 : position >= movable.length - 1}
                    aria-label={t.accessibleName(step === -1 ? 'today.edit.move_up' : 'today.edit.move_down', {card: label})}
                    onClick={() => {
                      change(moveCard(arranged, id, step), t('today.edit.moved', {card: label, position: position + step + 1, total: movable.length}));
                      setSelected(id);
                      setFocus({id, step});
                    }}>
                    {step === -1 ? <CaretUp aria-hidden="true" /> : <CaretDown aria-hidden="true" />}
                  </button>)}
              </div>
            </>}
          </li>;
        })}
      </ol>}
    {editing && <span id={pinnedId} hidden>{t('today.edit.pinned')}</span>}
    {sheetOpen && <Modal title={t('today.edit.add')} onClose={() => setSheetOpen(false)}>
      <AddWidgetSheet hidden={hidden} arranged={arranged} manage={manage} widgets={widgets} describe={describe} onPersonalSaved={onPersonalSaved}
        onAdd={item => change(setCardHidden(arranged, item.card.id, false), t('today.add.added', {card: item.card.label}))}
        onReset={() => change(undefined, t('today.add.reset_done'))}
        onAnnounce={setAnnouncement} />
    </Modal>}
    <p className="sr-only" role="status" aria-live="polite">{announcement}</p>
  </>;
}

/**
 * Add widget (ADR 0048 §4): for now, the widgets the member removed, to
 * bring back, and Reset; for members who manage reports on the server, the
 * reports the workspace shows everyone. Making widgets of one's own (the
 * pick-and-filter builder) comes with a later slice.
 */
function AddWidgetSheet({hidden, arranged, manage, widgets, describe, onPersonalSaved, onAdd, onReset, onAnnounce}: {hidden: ArrangedCard<AppCardContribution>[]; arranged: ArrangedCard<AppCardContribution>[]; manage?: WorkspaceCardsManagement; widgets?: PersonalWidgetsManagement; describe: TodayCardsProps['describe']; onPersonalSaved: () => void; onAdd: (item: ArrangedCard<AppCardContribution>) => void; onReset: () => void; onAnnounce: (message: string) => void}) {
  const t = useT();
  const [building, setBuilding] = useState<{widget?: PersonalWidget} | undefined>();
  if (widgets && building) {
    const {widget} = building;
    const save = async (input: PersonalWidgetInput) => {
      if (widget) await widgets.client.update(widgets.appId, widget.id, input);
      else await widgets.client.create(widgets.appId, input);
      onAnnounce(t(widget ? 'today.widget.saved' : 'today.widget.created', {card: input.label}));
      setBuilding(undefined);
      // The card keeps its id and the contributions may not change, so its answer is asked again here.
      if (widget) onPersonalSaved();
      widgets.onChanged();
    };
    return <WidgetBuilder objects={widgets.objects} describe={describe} widget={widget} onSave={save} onCancel={() => setBuilding(undefined)} />;
  }
  return <div className="today-add">
    {widgets && <OwnWidgetsSection widgets={widgets} onBuild={widget => setBuilding({widget})} onAnnounce={onAnnounce} />}
    <h3 className="today-own-widgets__title">{t('today.add.removed_title')}</h3>
    <p className="today-add__description">{t('today.add.description')}</p>
    {hidden.length === 0
      ? <p className="today-add__none">{t('today.add.none')}</p>
      : <ul className="today-add__list">
        {hidden.map(item => <li key={item.card.id} className="today-add__item">
          <span className="today-add__name">{item.card.label}</span>
          {item.card.workspace && <span className="today-add__workspace"><UsersThree aria-hidden="true" />{t('today.workspace_cards.badge')}</span>}
          <Button size="small" variant="secondary" aria-label={t.accessibleName('today.add.add_named', {card: item.card.label})} onClick={() => onAdd(item)}>
            <Plus aria-hidden="true" />{t('today.add.add')}
          </Button>
        </li>)}
      </ul>}
    {manage && <WorkspaceCardsSection manage={manage} arranged={arranged} onAnnounce={onAnnounce} />}
    <div className="today-add__actions">
      <Button size="small" variant="secondary" onClick={onReset}>{t('today.add.reset')}</Button>
    </div>
  </div>;
}

const failureMessages = {
  exists: 'today.workspace_cards.error.exists',
  limit: 'today.workspace_cards.error.limit',
  private: 'today.workspace_cards.error.private',
  missing: 'today.workspace_cards.error.missing',
  denied: 'today.workspace_cards.error.denied',
  unavailable: 'today.workspace_cards.error.unavailable',
} as const satisfies Record<WorkspaceCardFailure, string>;

const failureMessage = (reason: WorkspaceCardFailure) => failureMessages[reason];

type ReportsState = {status: 'loading'} | {status: 'error'} | {status: 'ready'; reports: Report[]};

/**
 * The workspace's cards for this app: a saved report shared with the
 * workspace can be added after the app's own cards, for every member who
 * can run it, and an added one taken off for everyone.
 */
function WorkspaceCardsSection({manage, arranged, onAnnounce}: {manage: WorkspaceCardsManagement; arranged: ArrangedCard<AppCardContribution>[]; onAnnounce: (message: string) => void}) {
  const t = useT();
  const headingId = useId();
  const descriptionId = useId();
  const statusId = useId();
  const [state, setState] = useState<ReportsState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [chosen, setChosen] = useState('');
  const [adding, setAdding] = useState(false);
  const [failure, setFailure] = useState<WorkspaceCardFailure | undefined>();
  const [removing, setRemoving] = useState<string | undefined>();
  const [removeFailure, setRemoveFailure] = useState<{card: string; reason: WorkspaceCardFailure} | undefined>();
  const {reports, appId, client, onChanged} = manage;
  useEffect(() => {
    const controller = new AbortController();
    setState({status: 'loading'});
    reports(controller.signal)
      .then(found => { if (!controller.signal.aborted) setState({status: 'ready', reports: found}); })
      .catch(() => { if (!controller.signal.aborted) setState({status: 'error'}); });
    return () => controller.abort();
  }, [reports, attempt]);
  const onApp = arranged.filter(item => item.card.workspace);
  const added = new Set(onApp.map(item => workspaceCardReport(item.card.id)).filter((id): id is string => id !== undefined));
  const full = added.size >= MAX_WORKSPACE_CARDS;
  const offered = state.status === 'ready' ? state.reports.filter(report => report.visibility === 'workspace' && !added.has(report.id)) : [];
  const choice = offered.find(report => report.id === chosen) ?? offered[0];
  const add = () => {
    if (!choice || adding) return;
    setAdding(true);
    setFailure(undefined);
    client.add(appId, choice.id).then(() => {
      onAnnounce(t('today.workspace_cards.added', {card: choice.name}));
      setChosen('');
      onChanged();
    }).catch(reason => setFailure(reason instanceof WorkspaceCardError ? reason.reason : 'unavailable'))
      .finally(() => setAdding(false));
  };
  const remove = (card: AppCardContribution, report: string) => {
    if (removing) return;
    setRemoving(card.id);
    setRemoveFailure(undefined);
    client.remove(appId, report).then(() => {
      onAnnounce(t('today.workspace_cards.removed', {card: card.label}));
      onChanged();
    }).catch(reason => {
      setRemoveFailure({card: card.label, reason: reason instanceof WorkspaceCardError ? reason.reason : 'unavailable'});
    }).finally(() => setRemoving(undefined));
  };
  return <section className="today-workspace-cards" aria-labelledby={headingId} aria-describedby={descriptionId}>
    <h3 id={headingId} className="today-workspace-cards__title">{t('today.workspace_cards.title')}</h3>
    <p id={descriptionId} className="today-add__description">{t('today.workspace_cards.description', {max: MAX_WORKSPACE_CARDS})}</p>
    {onApp.length > 0 && <ul className="today-add__list">
      {onApp.map(item => {
        const report = workspaceCardReport(item.card.id);
        return <li key={item.card.id} className="today-add__item">
          <span className="today-add__name">{item.card.label}</span>
          {report && <button type="button" className="ui-icon-button ui-icon-button--secondary today-add__remove" disabled={removing !== undefined}
            aria-busy={removing === item.card.id || undefined}
            aria-label={t.accessibleName('today.workspace_cards.remove', {card: item.card.label})}
            onClick={() => remove(item.card, report)}>
            <Trash aria-hidden="true" />
          </button>}
        </li>;
      })}
    </ul>}
    {removeFailure && <p className="today-edit-error" role="alert">{t(failureMessage(removeFailure.reason), {card: removeFailure.card})}</p>}
    {state.status === 'loading' && <Skeleton label={t.accessibleName('today.workspace_cards.loading')} lines={1} />}
    {state.status === 'error' && <div className="today-card__error">
      <p id={statusId} role="status">{t('today.workspace_cards.load_failed')}</p>
      <Button size="small" variant="secondary" aria-describedby={statusId} onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button>
    </div>}
    {state.status === 'ready' && (full
      ? <p className="today-workspace-cards__note">{t('today.workspace_cards.full', {max: MAX_WORKSPACE_CARDS})}</p>
      : offered.length === 0
        ? <p className="today-workspace-cards__note">{t(added.size > 0 ? 'today.workspace_cards.none_left' : 'today.workspace_cards.none_shared')}</p>
        : <div className="today-workspace-cards__add">
          <Select label={t('today.workspace_cards.report')} value={choice?.id ?? ''} disabled={adding} error={failure ? t(failureMessage(failure), {card: choice?.name ?? ''}) : undefined} onChange={event => { setChosen(event.target.value); setFailure(undefined); }}>
            {offered.map(report => <option key={report.id} value={report.id}>{report.name}</option>)}
          </Select>
          <Button size="small" variant="secondary" onClick={add} disabled={adding} aria-busy={adding || undefined}>{t('today.workspace_cards.add')}</Button>
        </div>)}
    {failure && <p className="sr-only" role="alert">{t(failureMessage(failure), {card: choice?.name ?? ''})}</p>}
  </section>;
}

const widgetFailureMessages: Record<WidgetFailure, MessageId> = {
  unusable: 'today.widget.error.unusable', invalid: 'today.widget.error.invalid', limit: 'today.widget.error.limit',
  missing: 'today.widget.error.missing', server_only: 'today.widget.error.server_only', unavailable: 'today.widget.error.unavailable',
};

type WidgetsState = {status: 'loading'} | {status: 'error'; reason: WidgetFailure} | {status: 'ready'; widgets: PersonalWidget[]};

/**
 * The member's own widgets on this app (ADR 0048 §4, §5): Make a widget,
 * and Edit or Delete each one. Only they see these widgets.
 */
function OwnWidgetsSection({widgets, onBuild, onAnnounce}: {widgets: PersonalWidgetsManagement; onBuild: (widget?: PersonalWidget) => void; onAnnounce: (message: string) => void}) {
  const t = useT();
  const headingId = useId();
  const [state, setState] = useState<WidgetsState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [removing, setRemoving] = useState<string | undefined>();
  const [failure, setFailure] = useState<{label: string; reason: WidgetFailure} | undefined>();
  const {client, appId, onChanged} = widgets;
  useEffect(() => {
    const controller = new AbortController();
    setState({status: 'loading'});
    client.list(appId, controller.signal)
      .then(found => { if (!controller.signal.aborted) setState({status: 'ready', widgets: found}); })
      .catch(reason => { if (!controller.signal.aborted) setState({status: 'error', reason: reason instanceof WidgetError ? reason.reason : 'unavailable'}); });
    return () => controller.abort();
  }, [client, appId, attempt]);
  const remove = (widget: PersonalWidget) => {
    if (removing) return;
    setRemoving(widget.id);
    setFailure(undefined);
    client.remove(appId, widget.id).then(() => {
      onAnnounce(t('today.widget.deleted', {card: widget.label}));
      setAttempt(value => value + 1);
      onChanged();
    }).catch(reason => setFailure({label: widget.label, reason: reason instanceof WidgetError ? reason.reason : 'unavailable'}))
      .finally(() => setRemoving(undefined));
  };
  const full = state.status === 'ready' && state.widgets.length >= MAX_PERSONAL_WIDGETS;
  return <section className="today-own-widgets" aria-labelledby={headingId}>
    <h3 id={headingId} className="today-own-widgets__title">{t('today.widget.own_title')}</h3>
    <p className="today-add__description">{t('today.widget.own_description')}</p>
    {state.status === 'loading' && <Skeleton label={t.accessibleName('today.widget.own_loading')} lines={1} />}
    {state.status === 'error' && (state.reason === 'server_only'
      ? <p className="today-workspace-cards__note">{t('today.widget.error.server_only')}</p>
      : <div className="today-card__error">
        <p role="status">{t('today.widget.own_failed')}</p>
        <Button size="small" variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button>
      </div>)}
    {state.status === 'ready' && state.widgets.length > 0 && <ul className="today-add__list">
      {state.widgets.map(widget => <li key={widget.id} className="today-add__item">
        <span className="today-add__name">{widget.label}</span>
        <button type="button" className="ui-icon-button ui-icon-button--secondary" disabled={removing !== undefined}
          aria-label={t.accessibleName('today.widget.edit', {card: widget.label})} onClick={() => onBuild(widget)}>
          <PencilSimple aria-hidden="true" />
        </button>
        <button type="button" className="ui-icon-button ui-icon-button--secondary today-add__remove" disabled={removing !== undefined}
          aria-busy={removing === widget.id || undefined}
          aria-label={t.accessibleName('today.widget.delete', {card: widget.label})} onClick={() => remove(widget)}>
          <Trash aria-hidden="true" />
        </button>
      </li>)}
    </ul>}
    {failure && <p className="today-edit-error" role="alert">{t(widgetFailureMessages[failure.reason])}</p>}
    {state.status === 'ready' && (full
      ? <p className="today-workspace-cards__note">{t('today.widget.full', {max: MAX_PERSONAL_WIDGETS})}</p>
      : <div className="today-add__actions"><Button size="small" onClick={() => onBuild()}><Plus aria-hidden="true" />{t('today.widget.make')}</Button></div>)}
  </section>;
}

/**
 * A widget of the member's own whose query no longer plans for them: it
 * says so, shows nothing of the records, and can be deleted (ADR 0048 §2).
 */
function UnavailableWidget({card, widgets, onAnnounce}: {card: AppCardContribution; widgets?: PersonalWidgetsManagement; onAnnounce: (message: string) => void}) {
  const t = useT();
  const headingId = useId();
  const [removing, setRemoving] = useState(false);
  const [failed, setFailed] = useState(false);
  const widgetId = personalWidgetId(card.id);
  const remove = () => {
    if (!widgets || !widgetId || removing) return;
    setRemoving(true);
    setFailed(false);
    widgets.client.remove(widgets.appId, widgetId).then(() => {
      onAnnounce(t('today.widget.deleted', {card: card.label}));
      widgets.onChanged();
    }).catch(() => setFailed(true)).finally(() => setRemoving(false));
  };
  return <section className={`today-card today-card--${card.presentation} today-card--unavailable`} aria-labelledby={headingId} data-card={card.id}>
    <header className="today-card__header"><h2 id={headingId} className="today-card__title">{card.label}</h2></header>
    <p className="today-card__empty"><LockSimple aria-hidden="true" /> {t('today.widget.no_access')}</p>
    {failed && <p className="today-edit-error" role="alert">{t('today.widget.error.unavailable')}</p>}
    {widgets && widgetId && <Button size="small" variant="secondary" onClick={remove} disabled={removing} aria-busy={removing || undefined}
      aria-label={t.accessibleName('today.widget.delete', {card: card.label})}>
      <Trash aria-hidden="true" />{t('today.widget.delete_short')}
    </Button>}
  </section>;
}

/** While `locked`, the phone's files cannot be read, and nothing of `shown` is on screen. */
type CardState = {status: 'loading'} | {status: 'missing'} | {status: 'error'} | {status: 'ready'; shown: ShownCard; locked: boolean};

/** How long a card on screen waits before each new try after a failure that may pass. */
const REREAD_MS = [1_000, 2_000, 4_000, 8_000];
/** How long it is tried again from the first failure on, whatever else asks for it meanwhile. */
const REREAD_FOR_MS = 15_000;

/** What the member does with one record on the `next` card. */
type Work = {
  record: string;
  /** The action whose fields, or confirmation, are open, and what was typed in them. */
  open: string | null;
  values: Record<string, string>;
  /** The action or `item:` tick saved now, until the card's new answer is in. */
  busy: string | null;
  failed: Refusal | null;
};

/** Whose way it is, and what this phone knows of it. */
type OpenWay = {record: string; action: string; /** Set when the action was run just now. */ left?: number; message: boolean};

/**
 * That work, held by the card and not by what it shows, so that it outlives
 * a lock that takes the content off the screen. It belongs to one record:
 * nothing typed, pressed or refused for one ever reaches another.
 */
type NextWork = {
  /** The screen of the way to a record: open once the card says that `action` started it. */
  way: OpenWay | null;
  setWay(way: OpenWay | null): void;
  memory: Ways;
  of(record: string): Work;
  /** Changes the work on `record`; does nothing once the card shows another, or none. */
  update(record: string, change: Partial<Work> | ((work: Work) => Partial<Work>)): void;
  /** The card shows this record now, or none. */
  showing(record: string | undefined): void;
  /** Runs `send` unless a request for `record` is still out, whatever the card showed since. */
  sending(record: string, name: string, send: () => Promise<void>): Promise<void>;
  isOut(record: string): boolean;
  /** Whether the card shows this record, or showed it last before a lock. */
  isShowing(record: string): boolean;
  /** What was sent without an answer, also by a card that was here before. */
  unanswered: Unanswered;
  /** What the last request came to, for a live region. */
  said: string;
  say(text: string): void;
  /** What became of the message the last action prepared (ADR 0041 §9). */
  messages: PreparedMessages;
  /** Whether focus was in the content that just left the card. */
  hadFocus: {current: boolean};
};

function useNextWork(prepare: PrepareMessage | undefined, unanswered: Unanswered, memory: Ways): NextWork {
  const [way, setWay] = useState<OpenWay | null>(null);
  const [work, setWork] = useState<Work | null>(null);
  const [said, say] = useState('');
  const messages = usePreparedMessage(prepare);
  /** The requests that are out, by record. */
  const out = useRef(new Map<string, string>());
  const hadFocus = useRef(false);
  const shown = useRef<string | undefined>(undefined);
  const [fixed] = useState(() => {
    const fresh = (record: string): Work => ({record, open: null, values: {}, busy: out.current.get(record) ?? null, failed: null});
    return {
      fresh,
      update: (record: string, change: Partial<Work> | ((work: Work) => Partial<Work>)) => setWork(current => {
        if (current?.record !== record) return current;
        return {...current, ...(typeof change === 'function' ? change(current) : change)};
      }),
      showing: (record: string | undefined) => {
        shown.current = record;
        setWork(current => record === undefined ? null : current?.record === record ? current : fresh(record));
      },
      isShowing: (record: string) => shown.current === record,
      sending: async (record: string, name: string, send: () => Promise<void>) => {
        if (out.current.has(record)) return;
        out.current.set(record, name);
        try {
          await send();
        } finally {
          out.current.delete(record);
        }
      },
      isOut: (record: string) => out.current.has(record),
    };
  });
  const {fresh, ...rest} = fixed;
  return {...rest, of: record => work?.record === record ? work : fresh(record), unanswered, said, say, messages, hadFocus, way, setWay, memory};
}

/** How long to wait before asking again a shell that did not say whether it draws maps. */
const MAP_AGAIN_MS = [500, 2_000] as const;

function TodayCard({card, client, lookups, unanswered, memory, onNavigate, onMissing, revision = 0}: {card: AppCardContribution; client: DashboardCardsClient; lookups: CardLookups; unanswered: Unanswered; memory: Ways; onNavigate: Navigate; onMissing: (id: string) => void; revision?: number}) {
  const t = useT();
  const {active} = useAppearance();
  const headingId = useId();
  const errorId = useId();
  const [state, setState] = useState<CardState>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  // Reading the card again, after the member changed its record or in the
  // background, keeps what it shows until the new answer is in: it does not
  // flash a skeleton, nor drop an action still being saved.
  const [refresh, setRefresh] = useState(0);
  const onScreen = useRef(false);
  onScreen.current = state.status === 'ready';
  /** When the reads since the last good one began to fail. */
  const failingSince = useRef<number | undefined>(undefined);
  const work = useNextWork(client.prepareMessage, unanswered, memory);
  const {showing} = work;
  useEffect(() => {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    setState(current => current.status === 'ready' ? current : {status: 'loading'});
    const read = (tried: number) => {
      client.card(card.id, card.presentation, controller.signal)
        .then(body => prepareCard(body, lookups))
        .then(shown => {
          if (controller.signal.aborted) return;
          failingSince.current = undefined;
          if (shown.presentation === 'next') showing(shown.record?.id);
          setState({status: 'ready', shown, locked: false});
        })
        .catch(failure => {
          if (controller.signal.aborted) return;
          const reason = failure instanceof DashboardCardsError ? failure.reason : 'invalid';
          failingSince.current ??= Date.now();
          const inTime = Date.now() - failingSince.current < REREAD_FOR_MS;
          const wait = onScreen.current && inTime && (reason === 'unavailable' || reason === 'locked') ? REREAD_MS[tried] : undefined;
          if (wait !== undefined) timer = setTimeout(() => read(tried + 1), wait);
          // A card on screen stays through a failure that may pass, for as
          // long as it is tried again; on a locked phone it stays without
          // its content. Any other refusal takes it away at once.
          setState(current => reason === 'missing' ? {status: 'missing'}
            : current.status === 'ready' && reason === 'locked' ? {...current, locked: true}
              : current.status === 'ready' && wait !== undefined ? current : {status: 'error'});
        });
    };
    read(0);
    return () => { controller.abort(); clearTimeout(timer); };
  }, [client, card.id, card.presentation, lookups, attempt, revision, refresh, showing]);
  const retry = useCallback(() => { failingSince.current = undefined; setAttempt(value => value + 1); }, []);
  const changed = useCallback(() => setRefresh(value => value + 1), []);
  const locked = state.status === 'ready' && state.locked;
  // Back in front, perhaps unlocked: a locked card is read again, with its whole time.
  useEffect(() => {
    const onShown = () => {
      if (document.visibilityState !== 'visible') return;
      failingSince.current = undefined;
      if (locked) changed();
    };
    document.addEventListener('visibilitychange', onShown);
    return () => document.removeEventListener('visibilitychange', onShown);
  }, [locked, changed]);
  // A yes to the arrival prompt changed a record from outside the card.
  useEffect(() => {
    window.addEventListener(arrivalStartedEvent, changed);
    return () => window.removeEventListener(arrivalStartedEvent, changed);
  }, [changed]);
  // A card the member cannot use reads exactly like one that does not exist:
  // neither is shown, and the board leaves out its whole widget.
  const missing = state.status === 'missing';
  useEffect(() => { if (missing) onMissing(card.id); }, [missing, onMissing, card.id]);
  // The next card is the hero: it carries the theme's ornament (ADR 0047 §4).
  const ornament = card.presentation === 'next' ? active.theme.ornament : 'none';
  // Its record's period sits on the label's row; with actions to take, the
  // card's description gives way to them (ADR 0041 §8).
  const next = state.status === 'ready' && !locked && state.shown.presentation === 'next' ? state.shown : undefined;
  const period = next?.record?.period;
  // The same records on the phone's map (ADR 0041 §10), where it has one.
  const deviceMap = useContext(DeviceMapContext);
  const listed = state.status === 'ready' && state.shown.presentation === 'list' ? state.shown : undefined;
  const mappable = deviceMap !== null && (listed?.map !== undefined || next?.journey !== undefined);
  /** Whether the device draws maps; undefined until it says or has kept silent for long, and in a browser. */
  const [hasMap, setHasMap] = useState<boolean>();
  const [mapOpen, setMapOpen] = useState(false);
  useEffect(() => {
    if (!deviceMap || !mappable) { setHasMap(undefined); return; }
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let silent = false;
    const ask = (tried: number) => {
      silent = false;
      void deviceMap.available(controller.signal).then(available => {
        if (controller.signal.aborted) return;
        // No answer is not a no: asked again soon, then whenever the app is back in front.
        const wait = available === null ? MAP_AGAIN_MS[tried] : undefined;
        if (wait !== undefined) { timer = setTimeout(() => ask(tried + 1), wait); return; }
        silent = available === null;
        setHasMap(available === true);
      });
    };
    ask(0);
    const onShown = () => { if (silent && document.visibilityState === 'visible') ask(MAP_AGAIN_MS.length); };
    document.addEventListener('visibilitychange', onShown);
    return () => { controller.abort(); clearTimeout(timer); document.removeEventListener('visibilitychange', onShown); };
  }, [deviceMap, mappable]);
  // Reading the card failed for good, or its records are no longer for a map: it does not open again by itself.
  useEffect(() => { if (mapOpen && state.status !== 'loading' && !mappable) setMapOpen(false); }, [mapOpen, mappable, state.status]);
  // Locked, its way closes with it: the member opens it again.
  const {setWay} = work;
  useEffect(() => { if (locked) setWay(null); }, [locked, setWay]);
  if (missing) return null;
  const title = <h2 id={headingId} className="today-card__title">{card.route ? <ShellLink route={card.route} onNavigate={onNavigate}>{card.label}</ShellLink> : card.label}</h2>;
  return <section className={`today-card today-card--${card.presentation}${ornament === 'none' ? '' : ' today-card--ornament'}`} aria-labelledby={headingId} aria-busy={state.status === 'loading' || undefined} data-card={card.id}>
    <HeroOrnament name={ornament} />
    <header className="today-card__header">
      {period ? <div className="today-card__row">{title}<p className="today-next__period">{periodText(period, t)}</p></div>
        : hasMap && listed && (listed.records.length > 0 || mapOpen) ? <div className="today-card__row today-card__row--map">{title}
          <Button size="small" variant="secondary" aria-haspopup="dialog" aria-label={t.accessibleName('today.map.open_named', {card: card.label})} onClick={() => setMapOpen(true)}>
            <MapTrifold aria-hidden="true" />{t('today.map.open')}
          </Button></div>
          : title}
      {card.description && !(next?.record && next.actions.length > 0) && <p className="today-card__description">{card.description}</p>}
    </header>
    {state.status === 'loading' && <Skeleton label={t.accessibleName('today.card.loading', {card: card.label})} lines={card.presentation === 'count' ? 1 : 3} />}
    {(state.status === 'error' || locked) && <div className="today-card__error">
      <p id={errorId} role="status">{t('today.card.failed')}</p>
      <Button size="small" variant="secondary" aria-describedby={errorId} onClick={retry}>{t('common.try_again')}</Button>
    </div>}
    {state.status === 'ready' && !locked && <CardBodyView describe={lookups.describe} map={hasMap === undefined ? undefined : hasMap ? deviceMap : null} card={card} shown={state.shown} client={client} work={work} onNavigate={onNavigate} onChanged={changed} />}
    {mapOpen && deviceMap && listed?.map && <TodayMap client={deviceMap} map={listed.map} records={listed.records} locked={locked} describe={lookups.describe} onNavigate={onNavigate} onChanged={changed} onClose={() => setMapOpen(false)} />}
  </section>;
}

function CardBodyView({map, card, shown, client, work, describe, onNavigate, onChanged}: {describe: CardLookups['describe']; /** The device's maps, `null` where it has none; undefined in a browser. */ map: DeviceMapClient | null | undefined; card: AppCardContribution; shown: ShownCard; client: DashboardCardsClient; work: NextWork; onNavigate: Navigate; onChanged: () => void}) {
  const t = useT();
  switch (shown.presentation) {
    case 'count':
      return <div className="today-count">
        <p className="today-count__value">{t.intl.formatNumber(shown.count)}</p>
        {shown.compare && <CountCompare count={shown.count} compare={shown.compare} />}
      </div>;
    case 'next':
      return <>
        {shown.record ? <NextRecord key={shown.record.id} record={shown.record} actions={shown.actions} checklist={shown.checklist} journey={shown.journey} map={map} client={client} work={work} describe={describe} onNavigate={onNavigate} onChanged={onChanged} /> : <p className="today-card__empty">{t('today.card.empty_next')}</p>}
        <p className="sr-only" aria-live="polite">{work.said}</p>
      </>;
    case 'list':
      return shown.records.length === 0
        ? <p className="today-card__empty">{t('today.card.empty_list')}</p>
        : <ul className="today-list">{shown.records.map(record => <li key={record.id} className="today-list__item">
          <RecordName record={record} onNavigate={onNavigate} />
          {record.fields.length > 0 && <Fields record={record} />}
        </li>)}</ul>;
    case 'report':
      return <ReportCard card={card} shown={shown} />;
  }
}

/**
 * A count's comparison period under the number: "2 yesterday", with the
 * change drawn as an arrow and a signed number, and said as a sentence, so
 * neither colour nor the arrow alone carries it.
 */
function CountCompare({count, compare}: {count: number; compare: CardCompare}) {
  const t = useT();
  const {direction, difference} = countTrend(count, compare);
  const amount = t.intl.formatNumber(compare.count);
  const change = t.intl.formatNumber(difference);
  const Icon = direction === 'up' ? ArrowUp : direction === 'down' ? ArrowDown : Equals;
  return <p className={`today-compare today-compare--${direction}`}>
    <span className="today-compare__trend" aria-hidden="true"><Icon weight="bold" />{direction === 'up' ? `+${change}` : direction === 'down' ? `\u2212${change}` : ''}</span>
    <span className="today-compare__period" aria-hidden="true">{t.rich('today.card.compare', {count: amount, label: quote(compare.label)})}</span>
    <span className="sr-only">{t.rich('today.card.compare_sentence', {direction, difference: change, count: amount, label: quote(compare.label)})}</span>
  </p>;
}

function RecordName({record, onNavigate}: {record: ShownRecord; onNavigate: Navigate}) {
  const t = useT();
  const name = record.name || t('today.card.unnamed');
  return <span className="today-record__name">{record.route ? <ShellLink route={record.route} onNavigate={onNavigate}>{name}</ShellLink> : name}</span>;
}

function Fields({record}: {record: ShownRecord}) {
  const t = useT();
  return <dl className="today-fields">
    {record.fields.map(field => {
      const standard = standardFieldName(field.key);
      return <div key={field.key} className="today-fields__item"><dt>{standard ? t(standard) : field.label}</dt><dd>{field.text}</dd></div>;
    })}
  </dl>;
}

/** Why running an action or ticking an item failed, said in the member's language, with the engine's issues. */
type Refusal = {message: string; issues: ValidationIssue[]; /** The object the refused record is of. */ object?: string};

/** What a refusal says of each field, by the field's own label once its object is described. */
function RefusedFields({refusal, describe}: {refusal: Refusal; describe: CardLookups['describe']}) {
  const t = useT();
  const [described, setDescribed] = useState<ObjectDescription | null>(null);
  const {object, issues} = refusal;
  useEffect(() => {
    let over = false;
    if (object && issues.length > 0) void describe(object).then(found => { if (!over) setDescribed(found); });
    return () => { over = true; };
  }, [object, issues, describe]);
  if (issues.length === 0) return null;
  return <ul>{issues.map(issue => <li key={`${issue.field}-${issue.code}`}>{described && described.apiName === object ? fieldIssueMessage(issue, described, t) : issueMessage(issue, t)}</li>)}</ul>;
}

function refusal(error: unknown, t: ReturnType<typeof useT>): Refusal {
  if (!(error instanceof ObjectsApiError)) return {message: t('today.next.failed'), issues: []};
  switch (error.reason) {
    case 'invalid': return {message: t('today.next.refused'), issues: error.issues};
    case 'conflict': return {message: t(error.code === 'quick_actions.not_offered' ? 'today.next.not_offered' : 'today.next.changed'), issues: []};
    case 'denied': return {message: t('today.next.denied'), issues: []};
    case 'missing': return {message: t('today.next.missing'), issues: []};
    case 'unavailable': return {message: t('today.next.failed'), issues: []};
  }
}

const isVersionConflict = (error: unknown) => error instanceof ObjectsApiError && error.code === 'records.version_conflict';

/**
 * Whether a refusal says what became of an action. A version conflict does:
 * the record is no longer the one it was sent for. For one sent the `first`
 * time so do the refusals the engine gives before it saves anything. Any
 * other may come after it was saved: the engine reads the record again for
 * its answer, and the phone may lock in between.
 */
function settles(error: unknown, first: boolean): boolean {
  return isVersionConflict(error) || (first && error instanceof ObjectsApiError && (error.reason === 'invalid' || error.reason === 'denied' || error.code === 'quick_actions.not_offered'));
}

/** A start and end in the member's locale: the times alone when both fall today. */
function periodText(period: {start: string; end: string}, t: ReturnType<typeof useT>): string {
  const start = new Date(period.start);
  const end = new Date(period.end);
  const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
  const time = (value: Date) => t.intl.formatTime(value, {hour: '2-digit', minute: '2-digit'});
  if (sameDay(start, end)) {
    const times = `${time(start)} \u2013 ${time(end)}`;
    return sameDay(start, new Date()) ? times : `${t.intl.formatDate(start, {day: 'numeric', month: 'short'})}, ${times}`;
  }
  const full = (value: Date) => t.intl.formatDate(value, {day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit'});
  return `${full(start)} \u2013 ${full(end)}`;
}

/**
 * The `next` card's record (ADR 0041 §8): its name, the fields it shows
 * through its lookup (a long text as a note), its fields and address on
 * one line (its period is on the card's label row); Navigate, the handoff to the member's maps (ADR 0041 §3), and
 * Call, which opens the dialler as the record page's does; the
 * quick actions its object declares and the engine offers the member on it
 * now; and, while the card shows one, its checklist to tick. Actions and
 * ticks run as the member through the engine, which refuses what they may
 * not do; the card then reads its record again.
 */
function NextRecord({record, actions, checklist, journey, map, client, work, describe, onNavigate, onChanged}: {describe: CardLookups['describe']; record: ShownRecord; actions: CardAction[]; checklist?: CardChecklist; journey?: CardJourney; map: DeviceMapClient | null | undefined; client: DashboardCardsClient; work: NextWork; onNavigate: Navigate; onChanged: () => void}) {
  const t = useT();
  const newTabId = useId();
  const formId = useId();
  const failureId = useId();
  const checklistId = useId();
  const {open, values, busy, failed} = work.of(record.id);
  const {update, isOut, hadFocus, messages} = work;
  const change = (next: Partial<Work>) => update(record.id, next);
  const here = useRef<HTMLDivElement>(null);
  // The next record takes the card while focus is in this one: focus goes to its name, not to the top of the page.
  useLayoutEffect(() => {
    const element = here.current;
    if (hadFocus.current && document.activeElement === document.body) element?.querySelector<HTMLElement>('.today-next__name a')?.focus({preventScroll: true});
    hadFocus.current = false;
    return () => { hadFocus.current = element?.contains(document.activeElement) ?? false; };
  }, [hadFocus]);
  const address = readAddress(record.address);
  const maps = address ? mapsWebUrl(address) : null;
  const directions = address ? mapsDirectionsUrl(address) : null;
  const call = telHref(record.call?.number);
  // Whose number it is: said to everyone, and shown when it is nobody the card names.
  const callee = record.call?.name ?? record.call?.number ?? '';
  const calleeShown = callee === record.name || record.through?.some(field => field.text === callee) === true;
  const object = record.route ? routeObject(record.route) : undefined;
  const version = record.version;
  // Only what this host can run, on a record whose version the card read.
  const offered = client.runAction && object && version !== undefined ? actions : [];
  const tickable = client.tick ? checklist : undefined;
  // Known before a tick can be refused, so that the refusal is said once, with its field's label.
  const tickedObject = tickable?.object;
  useEffect(() => { if (tickedObject) void describe(tickedObject); }, [tickedObject, describe]);
  const opened = offered.find(action => action.name === open);
  // A press stays busy until the card's new answer is in: the button keeps
  // focus (aria-disabled, not disabled) and cannot be pressed twice. An
  // answer read while the request is still out does not end it.
  useEffect(() => { if (!isOut(record.id)) update(record.id, {busy: null}); }, [record, checklist, update, isOut]);
  const fail = (error: unknown, of?: string, again = false) => {
    const failure = again && isVersionConflict(error) ? {message: t('today.next.maybe_saved'), issues: []} : refusal(error, t);
    change({busy: null, failed: {...failure, object: of}});
    // Another record has the card now: say whose it was.
    if (!work.isShowing(record.id)) work.say(t('today.next.failed_for', {record: record.name || t('today.card.unnamed'), reason: failure.message}));
    // A record that changed, or an action no longer offered: show it as it is now.
    if (error instanceof ObjectsApiError && (error.reason === 'conflict' || error.reason === 'missing')) onChanged();
  };
  const run = async (action: CardAction, confirmed = false) => {
    if (!client.runAction || !object || version === undefined) return;
    // One that asks for fields, or confirms, takes a second press.
    if (!confirmed && (action.fields.length > 0 || action.confirm === true) && open !== action.name) {
      change({open: action.name, failed: null});
      return;
    }
    change({busy: action.name, failed: null});
    work.say('');
    messages.clear();
    const given = Object.fromEntries(action.fields.flatMap(field => {
      const value = (values[field.key] ?? '').trim();
      return value ? [[field.key, value]] : [];
    }));
    const {runAction} = client;
    const key = JSON.stringify([object, record.id, action.name]);
    const again = work.unanswered.has(key);
    try {
      await work.sending(record.id, action.name, async () => {
        const sent = work.unanswered.get(key);
        work.unanswered.set(key, sent ?? version);
        try {
          await runAction(object, record.id, action.name, sent ?? version, given);
          work.unanswered.delete(key);
        } catch (error) {
          if (settles(error, sent === undefined)) work.unanswered.delete(key);
          throw error;
        }
        change({open: null, values: {}});
        work.say(t('today.next.ran', {action: action.label}));
        // The action is saved. One that prepares a message then has it
        // written and opened, in the iPhone app only.
        let opened = false;
        const left = Date.now();
        if (action.message) {
          const told = await messages.run(object, record.id, action.name);
          if (told) work.say(told);
          opened = told === t(messageNotices.ready);
        }
        // Its way opens once the card, read again, says it is one.
        work.setWay({record: record.id, action: action.name, left, message: opened});
      });
      onChanged();
    } catch (error) {
      fail(error, object, again);
    }
  };
  const tick = async (item: CardChecklist['items'][number], done: boolean) => {
    if (!client.tick || !tickable) return;
    const {tick: send} = client;
    change({busy: `item:${item.id}`, failed: null});
    work.say('');
    try {
      await work.sending(record.id, `item:${item.id}`, async () => {
        await send(tickable.object, item.id, tickable.done, done, item.version);
        work.say(t(done ? 'today.next.ticked' : 'today.next.unticked', {item: item.name || t('today.card.unnamed')}));
      });
      onChanged();
    } catch (error) {
      fail(error, tickable.object);
    }
  };
  // The way's screen follows what the device can do: without a map, it opens for the directions or the message, and not at all for neither.
  const directionsHere = useDirections().here;
  const textsHere = useMessagesOpen(journey?.message === true && client.prepareMessage !== undefined);
  const texts = textsHere === true;
  const opens = map !== undefined && (map !== null || directionsHere || texts);
  const {setWay} = work;
  // It stays on the card, and does not open by itself later.
  const stays = journey !== undefined && map === null && !opens && (!journey.message || client.prepareMessage === undefined || textsHere === false);
  useEffect(() => { if (stays) setWay(null); }, [stays, setWay]);
  // The way to the record, on its own screen, while it is open and the record says it is one.
  const way = journey && opens && work.way?.record === record.id && work.way.action === journey.action ? work.way : null;
  const ways = work.memory;
  useEffect(() => { if (!journey) ways.delete(record.id); }, [journey, ways, record.id]);
  // About when they arrive is the shell's to know: read again with the card, so the two never differ.
  const [, reread] = useState(0);
  const going = useRef(journey);
  going.current = journey;
  const leadsTo = journey && JSON.stringify(journey.to ?? null);
  useEffect(() => {
    if (!map || leadsTo === undefined) return;
    const controller = new AbortController();
    const before = ways.get(record.id);
    void map.arrival(record.id, controller.signal).then(at => {
      // A route shown meanwhile is newer than this answer.
      if (controller.signal.aborted || !going.current || ways.get(record.id) !== before) return;
      if (before === undefined && at === null) return;
      arrives(ways, record.id, going.current, at ?? undefined);
      reread(count => count + 1);
    }).catch(() => undefined);
    return () => controller.abort();
  }, [map, leadsTo, ways, record.id, record.version]);
  // Closed, focus goes to what opens it again when what it opened from is gone.
  const wayOpen = way !== null;
  const wasOpen = useRef(false);
  useEffect(() => {
    if (wasOpen.current && !wayOpen && document.activeElement === document.body) here.current?.querySelector<HTMLElement>('.today-next__way button, .today-next__name a')?.focus();
    wasOpen.current = wayOpen;
  }, [wayOpen]);
  const failure = (id?: string) => failed && <div className="today-next__failure" id={id} role="alert">
    <p>{failed.message}</p>
    <RefusedFields refusal={failed} describe={describe} />
  </div>;
  const setValue = (key: string, value: string) => update(record.id, current => ({values: {...current.values, [key]: value}}));
  const ticked = tickable?.items.filter(item => item.done).length ?? 0;
  return <div className="today-next" ref={here}>
    <p className="today-next__name"><RecordName record={record} onNavigate={onNavigate} /></p>
    {record.through?.filter(field => !field.long).map(field => <p key={field.key} className="today-next__through" aria-label={`${field.label}: ${field.text}`}>{field.text}</p>)}
    {record.fields.length > 0 && <Fields record={record} />}
    {address && <address className="today-next__address" aria-label={t('today.card.address')}>
      <MapPin aria-hidden="true" weight="fill" />
      <span className="today-next__line">{addressLines(address).join(', ')}</span>
    </address>}
    {record.through?.filter(field => field.long).map(field => <p key={field.key} className="today-next__note today-next__note--clamped" aria-label={`${field.label}: ${field.text}`}>{field.text}</p>)}
    {tickable && tickable.items.length > 0 && <div className="today-checklist" role="group" aria-labelledby={checklistId}>
      <p className="today-checklist__title" id={checklistId}>{t('today.next.checklist', {done: t.intl.formatNumber(ticked), total: t.intl.formatNumber(tickable.items.length)})}</p>
      <ul className="today-checklist__items">{tickable.items.map(item => {
        const label = <span className="today-checklist__label"><span className="today-checklist__name">{item.name || t('today.card.unnamed')}</span>{item.required && <span className="today-checklist__required">{t('today.next.required')}</span>}</span>;
        return <li key={item.id} className={`today-checklist__item${item.done ? ' today-checklist__item--done' : ''}`}>
          {item.editable
            ? <label className="today-checklist__tick">
              <input type="checkbox" checked={item.done} aria-disabled={busy !== null || undefined} aria-busy={busy === `item:${item.id}` || undefined} onChange={event => { if (busy === null) void tick(item, event.currentTarget.checked); }} />
              {label}
            </label>
            : <span className="today-checklist__tick today-checklist__tick--read-only">
              {item.done ? <CheckCircle aria-hidden="true" weight="fill" /> : <Circle aria-hidden="true" />}
              {label}
              <span className="sr-only">{t(item.done ? 'today.next.item_done' : 'today.next.item_open')}</span>
            </span>}
        </li>;
      })}</ul>
    </div>}
    {opened && opened.fields.length > 0 && <div className="today-next__form" id={formId} role="group" aria-label={opened.label}>
      {opened.fields.map(field => {
        const id = `${formId}-${field.key}`;
        return <div key={field.key} className="ui-field">
          <label className="ui-field__label" htmlFor={id}>{field.label}</label>
          {field.type === 'long_text'
            ? <textarea id={id} className="ui-field__control today-next__notes" rows={3} value={values[field.key] ?? ''} disabled={busy !== null} onChange={event => setValue(field.key, event.currentTarget.value)} />
            : <input id={id} className="ui-field__control" type="text" value={values[field.key] ?? ''} disabled={busy !== null} onChange={event => setValue(field.key, event.currentTarget.value)} />}
        </div>;
      })}
    </div>}
    {journey && opens && <JourneyOpener journey={journey} record={record.id} ways={ways} map={map !== null} onOpen={() => work.setWay({record: record.id, action: journey.action, message: false})} />}
    {(directions || maps || call || offered.length > 0) && <div className={`today-next__actions${offered.length > 0 ? ' today-next__actions--quick' : ''}`}>
      {(directions || call) && <div className="today-next__go">
        {directions && <DirectionsLink address={record.address} label={t(offered.length > 0 ? 'today.card.navigate' : 'today.card.directions')} className="ui-button ui-button--primary ui-button--medium today-action today-action--navigate" />}
        {call && <a className="ui-button ui-button--secondary ui-button--medium today-action today-action--call" href={call} aria-label={t.accessibleName('objects.record.call_name', {name: callee})}><span><Phone aria-hidden="true" weight="bold" />{calleeShown ? t('objects.record.call') : t('objects.record.call_name', {name: callee})}</span></a>}
      </div>}
      {maps && offered.length === 0 && <a className="ui-button ui-button--secondary ui-button--medium today-action" href={maps} target="_blank" rel="noopener noreferrer" aria-describedby={newTabId}><span><MapPin aria-hidden="true" />{t('today.card.open_in_maps')}</span></a>}
      {maps && offered.length === 0 && <span id={newTabId} hidden>{t('today.card.new_tab')}</span>}
      {offered.length > 0 && <div className="today-next__quick">
        {offered.map(action => <Button key={action.name} variant="secondary" size="medium" className="today-action" aria-busy={busy === action.name || undefined} aria-disabled={busy !== null || undefined} aria-describedby={failed ? failureId : undefined} aria-controls={action.fields.length > 0 && open === action.name ? formId : undefined} aria-expanded={action.fields.length > 0 ? open === action.name : undefined} aria-label={open === action.name ? t.accessibleName('today.next.confirm_action', {action: action.label}) : undefined} onClick={() => { if (busy === null) void run(action); }}>{busy === action.name && <SpinnerGap aria-hidden="true" className="ui-spin" weight="bold" />}{open === action.name ? t('today.next.confirm') : action.label}</Button>)}
        {opened && <Button variant="quiet" size="medium" className="today-action today-action--cancel" aria-disabled={busy !== null || undefined} onClick={() => { if (busy === null) change({open: null, failed: null}); }}>{t('common.cancel')}</Button>}
      </div>}
    </div>}
    {!way && failure(failureId)}
    {!way && <PreparedMessageNotice messages={messages} record={record.id} className="today-next__message" />}
    {way && journey && map !== undefined && <Journey key={map ? 'map' : 'no-map'} map={map} texts={texts} journey={journey} record={record} period={record.period ? periodText(record.period, t) : ''} ways={ways} left={way.left} message={way.message}
      start={offered.find(action => action.fields.length === 0 && action.confirm !== true && action.name !== journey.undo?.name)} busy={busy}
      failure={<>{failure()}{messages.outcome?.state !== 'ready' && <PreparedMessageNotice messages={messages} record={record.id} className="today-next__message" />}</>}
      onStart={action => { void run(action, true); }} onUndo={action => { void run(action, true); }}
      onMessage={() => { void messages.run(journey.object, record.id, journey.action); }} onChanged={onChanged} onClose={() => work.setWay(null)} />}
  </div>;
}

/** A column key as a heading: the field's API name without its plugin, in words. */
function columnHeading(key: string): string {
  const name = key.includes(':') ? key.slice(key.lastIndexOf(':') + 1) : key;
  const words = name.replace(/_/g, ' ').trim();
  return words ? `${words[0]?.toUpperCase() ?? ''}${words.slice(1)}` : key;
}

/** A `report` card: the report's chart when it has one, else its rows as a table. */
function ReportCard({card, shown}: {card: AppCardContribution; shown: Extract<ShownCard, {presentation: 'report'}>}) {
  const t = useT();
  if (shown.rows.length === 0) return <p className="today-card__empty">{t('today.card.empty_report')}</p>;
  const result = {object: '', columns: shown.columns, rows: shown.rows, nextCursor: null};
  const charted = shown.report.chart !== 'table' && shown.report.valueColumn !== null;
  if (charted) return <div className="today-report"><ReportChartView report={shown.report} result={result} /></div>;
  return <div className="today-report object-table-wrap"><table className="object-table today-report__table">
    <caption className="sr-only">{t('today.card.report_rows', {card: card.label})}</caption>
    <thead><tr>{shown.columns.map(column => <th key={column.key} scope="col">{columnHeading(column.key)}</th>)}</tr></thead>
    <tbody>{shown.rows.map((row, index) => <tr key={index}>{shown.columns.map(column => <td key={column.key}>{formatCell(row[column.key])}</td>)}</tr>)}</tbody>
  </table></div>;
}
