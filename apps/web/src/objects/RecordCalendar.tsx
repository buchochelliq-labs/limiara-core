import {useEffect, useMemo, useRef, useState, type CSSProperties, type DragEvent, type KeyboardEvent, type PointerEvent, type ReactNode} from 'react';
import {ArrowsOutCardinal, CaretLeft, CaretRight, Plus} from '@phosphor-icons/react';
import {Alert, Button, EmptyState, IconButton, Modal, Select, Skeleton, TextField} from '../components/ui';
import {useResponsiveFormFactor} from '../hooks/useResponsiveFormFactor';
import {canEditField, ObjectsApiError, type ObjectDescription, type ObjectField, type ObjectsClient} from './api';
import {activeText, quote, useLanguage, useT, type MessageId, type MessageValues} from '../i18n';
import {firstDayOfWeek, usableLocale} from './calendarLocale';
import {fieldIssueMessage} from './issues';
import {addDays, CALENDAR_MAX_ENTRIES, CALENDAR_MAX_PAGES, CALENDAR_PAGE, calendarEndOf, continues, dayKey, END_KEY, endsOn, entriesByDay, entryFromRow, firstHour, hoursCovered, inputValue, movedEnd, movedValue, nudgedEnd, parseDayKey, rangeQuery, resizedEnd, sameValue, shiftAnchor, slotValue, startOfDay, startOfWeek, timedLanes, timedPlace, valueFromInput, VALUE_KEY, viewRange, type CalendarEntry, type CalendarStatus, type CalendarView, type DayKey} from './calendarRange';

/** Values a new record starts with; the same shape the record form takes as presets. */
type SlotPresets = Record<string, {value: string; label: string}>;

/** A loaded range's entries; `range` is the first and last day it was loaded for. */
type Loaded = {entries: CalendarEntry[]; truncated: boolean; range: string};
type Load = {status: 'loading'} | {status: 'ready'; value: Loaded} | {status: 'denied'} | {status: 'local'} | {status: 'unavailable'};
type WideView = Exclude<CalendarView, 'agenda'>;

/** Entries a month cell lists before it offers the rest in the day view. */
export const MONTH_CELL_ENTRIES = 3;

type RecordCalendarProps = {
  client: ObjectsClient;
  object: ObjectDescription;
  /** The object's calendar fields (`calendarFieldsOf`); at least one. */
  fields: ObjectField[];
  search?: string;
  status?: CalendarStatus;
  /** Opens a record. */
  onOpen: (id: string) => void;
  /** Opens the record form with the slot's date; left out, no slot offers New. */
  onNew?: (presets: SlotPresets) => void;
  /** Today, for tests and previews; the member's clock otherwise. */
  today?: Date;
  /** The locale names, formats and the first day of the week come from; the member's format locale (ADR 0042 §7) by default. */
  locale?: string;
  /** Whose choices of field and range these are, so another workspace or member on this device keeps their own. */
  preferenceScope?: PreferenceScope;
};

/** The workspace and member a device remembers view choices for. */
export type PreferenceScope = {workspaceId: string; memberId?: string};

/** The storage key of a remembered view choice: per workspace and member when the scope is known. */
export function preferenceKey(kind: 'view' | 'calendar', apiName: string, scope?: PreferenceScope): string {
  const owner = scope ? [scope.workspaceId, scope.memberId].filter((part): part is string => Boolean(part)).map(encodeURIComponent).join('.') : '';
  return owner ? `limiara.objects.${kind}.${owner}.${apiName}` : `limiara.objects.${kind}.${apiName}`;
}

type Focus = {day: DayKey; hour?: number};

const rangeNames: Record<WideView, MessageId> = {month: 'objects.calendar.month', week: 'objects.calendar.week', day: 'objects.calendar.day'};

/** Date and time formats of one locale; the hour cycle (12 or 24 hours) is the locale's. */
function formatsFor(locale: string) {
  const formatter = (options: Intl.DateTimeFormatOptions) => {
    try {
      return new Intl.DateTimeFormat(locale, options);
    } catch {
      // A locale Intl refuses formats in the engine's default.
      return new Intl.DateTimeFormat(undefined, options);
    }
  };
  const format = (options: Intl.DateTimeFormatOptions) => {
    const made = formatter(options);
    return (date: Date) => made.format(date);
  };
  const shortRange = formatter({day: 'numeric', month: 'short', year: 'numeric'});
  return {
    longDay: format({weekday: 'long', day: 'numeric', month: 'long'}),
    fullDay: format({weekday: 'long', day: 'numeric', month: 'long', year: 'numeric'}),
    monthYear: format({month: 'long', year: 'numeric'}),
    weekdayLong: format({weekday: 'long'}),
    weekdayShort: format({weekday: 'short'}),
    weekdayNarrow: format({weekday: 'narrow'}),
    dayNumber: format({day: 'numeric'}),
    time: format({hour: 'numeric', minute: '2-digit'}),
    shortDay: format({day: 'numeric', month: 'short'}),
    // Engines without formatRange show both days in the range message.
    range: (start: Date, end: Date) => typeof shortRange.formatRange === 'function' ? shortRange.formatRange(start, end) : activeText('objects.calendar.range', {start: shortRange.format(start), end: shortRange.format(end)}),
  };
}

/**
 * The calendar view (#357): an object's records on the days of one of its
 * date or date-time fields, in the member's time zone and locale. Month,
 * week and day views on wider screens, an agenda with a day strip on
 * phones. Only the shown days are fetched, through the record query
 * language as the member. An entry moves by dragging it, or through its
 * Move button and dialog, which keyboard and touch users get too; either
 * saves an ordinary update with the record's version, so validation,
 * field-level security, sharing and audit apply, and a refused move puts
 * the entry back. When the field is the one the object is scheduled by and
 * the object declares where entries end, each entry spans its start to its
 * end, and a move takes the end along in the same update, keeping the
 * entry's length.
 */
export function RecordCalendar({client, object, fields, search, status = 'active', onOpen, onNew, today: givenToday, locale: givenLocale, preferenceScope}: RecordCalendarProps) {
  const t = useT();
  const {formatLocale, language} = useLanguage();
  const locale = useMemo(() => usableLocale(givenLocale ?? formatLocale), [givenLocale, formatLocale]);
  const firstDay = useMemo(() => givenLocale ? firstDayOfWeek(locale) : firstDayOfWeek(locale, language), [givenLocale, language, locale]);
  const formats = useMemo(() => formatsFor(locale), [locale]);
  // Days and times come from Intl and carry no outside text, so a phrase made of them alone needs no isolates.
  const when = t.accessibleName;
  const compact = useResponsiveFormFactor() === 'compact';
  const storageKey = preferenceKey('calendar', object.apiName, preferenceScope);
  const stored = useMemo(() => storedCalendar(storageKey), [storageKey]);
  const [fieldName, setFieldName] = useState(() => fields.some(item => item.apiName === stored.field) ? stored.field : fields[0]?.apiName);
  const field = fields.find(item => item.apiName === fieldName) ?? fields[0];
  const end = field ? calendarEndOf(object, field) : undefined;
  const [wideView, setWideView] = useState<WideView>(stored.view);
  const view: CalendarView = compact ? 'agenda' : wideView;
  const today = useMemo(() => startOfDay(givenToday ?? new Date()), [givenToday]);
  const [anchor, setAnchor] = useState(today);
  const range = useMemo(() => viewRange(view, anchor, firstDay), [view, anchor, firstDay]);
  const [load, setLoad] = useState<Load>({status: 'loading'});
  const [attempt, setAttempt] = useState(0);
  const [moving, setMoving] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [announcement, setAnnouncement] = useState('');
  const [moveDialog, setMoveDialog] = useState<CalendarEntry | null>(null);
  const [dragging, setDragging] = useState<CalendarEntry | null>(null);
  // The day the dragged entry was picked up from: a later day of an entry that carries on moves it by whole days.
  const dragDay = useRef<Date | null>(null);
  const [dropTarget, setDropTarget] = useState('');
  // An end being dragged or nudged: drawn at once, saved on release or Enter.
  const [resizing, setResizing] = useState<{id: string; end: Date} | null>(null);
  const resizeDrag = useRef<{entry: CalendarEntry; day: Date; startY: number; cell: HTMLElement; firstRow: number} | null>(null);
  const [focus, setFocus] = useState<Focus>({day: dayKey(today)});
  const focusPending = useRef(false);
  // Counts loads, so a move that settles after another load began leaves that load's entries alone.
  const loadGeneration = useRef(0);
  const gridRef = useRef<HTMLTableElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const titleId = `calendar-title-${object.keyPrefix}`;

  const startKey = dayKey(range.start);
  const endKey = dayKey(range.end);
  useEffect(() => {
    if (!field) return;
    const controller = new AbortController();
    loadGeneration.current += 1;
    setLoad({status: 'loading'});
    (async () => {
      const q = rangeQuery(object, field, range, {search, status, end});
      const entries: CalendarEntry[] = [];
      let cursor: string | undefined;
      let truncated = false;
      // Pages are capped as well as entries, so rows left out never keep the loop going.
      let pages = 0;
      do {
        pages += 1;
        const page = await client.query(q, {cursor, pageSize: CALENDAR_PAGE, includeArchived: status !== 'active'}, controller.signal);
        for (const row of page.rows) {
          const entry = entryFromRow(field, row);
          if (entry) entries.push(entry);
        }
        cursor = page.nextCursor ?? undefined;
        if (cursor && (entries.length >= CALENDAR_MAX_ENTRIES || pages >= CALENDAR_MAX_PAGES)) { truncated = true; break; }
      } while (cursor);
      if (!controller.signal.aborted) setLoad({status: 'ready', value: {entries: entries.slice(0, CALENDAR_MAX_ENTRIES), truncated, range: `${startKey}|${endKey}`}});
    })().catch(reason => { if (!controller.signal.aborted) setLoad(failedLoad(reason)); });
    return () => controller.abort();
    // `range` is keyed by its first and last day.
  }, [client, object, field, end, startKey, endKey, search, status, attempt]);

  // The grid keeps one cell in the tab order: the focused day while it is shown, else today or the first day.
  const shownKeys = useMemo(() => new Set(range.days.map(dayKey)), [range]);
  const activeDay = shownKeys.has(focus.day) ? focus.day : shownKeys.has(dayKey(today)) ? dayKey(today) : view === 'month' ? dayKey(new Date(anchor.getFullYear(), anchor.getMonth(), 1)) : startKey;
  const timed = field?.type === 'date_time' && (view === 'week' || view === 'day');
  const activeHour = timed ? focus.hour ?? 9 : undefined;
  // A focus request waits while a new range loads, for the grid that shows it.
  useEffect(() => {
    if (!focusPending.current || load.status === 'loading' || (load.status === 'ready' && load.value.range !== `${startKey}|${endKey}`)) return;
    focusPending.current = false;
    gridRef.current?.querySelector<HTMLElement>(`[data-cell="${cellKey(activeDay, activeHour)}"]`)?.focus();
  });
  // The time grid opens at the working day.
  useEffect(() => {
    const row = scrollRef.current?.querySelector<HTMLElement>('[data-hour="7"]');
    if (scrollRef.current && row) scrollRef.current.scrollTop = row.offsetTop - (scrollRef.current.querySelector('thead')?.offsetHeight ?? 0);
  }, [timed, view, field?.apiName, load.status]);

  if (!field) return null;

  // An end the member may read but not change would be left behind by a move, so the entry cannot move.
  const editable = object.access.edit && canEditField(field) && (!end || canEditField(end));
  const creatable = onNew !== undefined && object.access.create && canEditField(field);
  const objects = object.pluralLabel.toLowerCase();
  const loaded = load.status === 'ready' ? load.value.entries : [];
  const entries = resizing ? loaded.map(entry => entry.id === resizing.id ? {...entry, end: resizing.end} : entry) : loaded;
  // An entry with an end is on every day it covers.
  const byDay = entriesByDay(entries, range.days);
  const title = view === 'month' ? formats.monthYear(anchor) : view === 'day' ? formats.fullDay(anchor) : formats.range(range.start, addDays(range.end, -1));
  const zone = zoneName();
  const dayLabel = (day: Date, count: number, hour?: number) => {
    const values = {day: formats.longDay(day), hour: hour === undefined ? '' : formatHour(hour), count};
    if (hour === undefined) return count ? t.accessibleName('objects.calendar.day_entries', values) : values.day;
    return t.accessibleName(count ? 'objects.calendar.day_hour_entries' : 'objects.calendar.day_hour', values);
  };
  const moment = (entry: CalendarEntry) => {
    const start = entry.allDay ? formats.longDay(entry.at) : when('objects.calendar.day_at', {day: formats.longDay(entry.at), time: formats.time(entry.at)});
    if (!entry.end || entry.end.getTime() === entry.at.getTime()) return start;
    const sameDay = dayKey(entry.end) === entry.day;
    if (entry.allDay) return sameDay ? start : when('objects.calendar.until', {start, end: formats.longDay(entry.end)});
    return when('objects.calendar.until', {start, end: sameDay ? formats.time(entry.end) : when('objects.calendar.day_at', {day: formats.longDay(entry.end), time: formats.time(entry.end)})});
  };
  /**
   * The entry's time as its label shows it on a day: the start, or the start
   * to the end; a date entry shows its last day when it runs past its first.
   * On a day it carries on into, it shows where it ends.
   */
  const shownTime = (entry: CalendarEntry, day?: Date) => {
    const later = entry.end && entry.end.getTime() !== entry.at.getTime() ? entry.end : undefined;
    if (later && day && continues(entry, day)) {
      const sameDay = dayKey(later) === dayKey(day);
      return when('objects.calendar.until_short', {end: entry.allDay ? formats.shortDay(later) : sameDay ? formats.time(later) : when('objects.calendar.day_time', {day: formats.shortDay(later), time: formats.time(later)})});
    }
    if (entry.allDay) return later && dayKey(later) !== entry.day ? when('objects.calendar.until_short', {end: formats.shortDay(later)}) : '';
    if (!later) return formats.time(entry.at);
    return when('objects.calendar.range', {start: formats.time(entry.at), end: dayKey(later) === entry.day ? formats.time(later) : when('objects.calendar.day_time', {day: formats.shortDay(later), time: formats.time(later)})});
  };
  function formatHour(hour: number) { return formats.time(new Date(2000, 0, 1, hour)); }

  const chooseField = (apiName: string) => { setFieldName(apiName); rememberCalendar(storageKey, {field: apiName, view: wideView}); };
  const chooseView = (next: WideView) => { setWideView(next); rememberCalendar(storageKey, {field: field.apiName, view: next}); };
  const go = (next: Date) => { setAnchor(startOfDay(next)); setFocus(current => ({...current, day: dayKey(next)})); };

  const replace = (id: string, next: CalendarEntry) => setLoad(current => current.status !== 'ready' ? current : {status: 'ready', value: {...current.value, entries: current.value.entries.map(item => item.id === id ? next : item)}});

  /** Saves a move; resolves to the problem, or an empty string when it saved. A drag shows the problem above the calendar; the dialog shows its own. */
  const move = async (entry: CalendarEntry, value: string, fromDialog = false): Promise<string> => {
    if (moving || sameValue(field, value, entry.value)) return '';
    // The end moves as far as the start, in the same update.
    const endValue = end ? movedEnd(field, entry.value, value, entry.endValue) : undefined;
    const optimistic = entryFromRow(field, {id: entry.id, name: entry.name, version: entry.version, [VALUE_KEY]: value, [END_KEY]: endValue});
    if (!optimistic) return t('objects.calendar.invalid_date');
    setError('');
    setMoving(entry.id);
    replace(entry.id, optimistic);
    const generation = loadGeneration.current;
    const settle = (next: CalendarEntry) => { if (loadGeneration.current === generation) replace(entry.id, next); };
    try {
      const values = end && endValue !== undefined ? {[field.apiName]: value, [end.apiName]: endValue} : {[field.apiName]: value};
      const saved = await client.updateRecord(object.apiName, entry.id, entry.version, values);
      const savedValue = saved.values[field.apiName];
      const savedEnd = end ? saved.values[end.apiName] : undefined;
      const next = entryFromRow(field, {id: saved.id, name: saved.name, version: saved.version, [VALUE_KEY]: typeof savedValue === 'string' ? savedValue : value, [END_KEY]: typeof savedEnd === 'string' ? savedEnd : endValue}) ?? optimistic;
      settle(next);
      setAnnouncement(t.accessibleName('objects.calendar.moved', {name: next.name, when: moment(next)}));
      return '';
    } catch (reason) {
      settle(entry);
      const problem = moveProblem(t, reason, entry.name, object, field.label);
      if (!fromDialog) setError(problem);
      return problem;
    } finally {
      setMoving(null);
    }
  };

  /** Saves a new end from a drag of the bottom edge or the arrow keys; a problem shows above the calendar. */
  const resize = async (entry: CalendarEntry, endAt: Date) => {
    if (moving || !end || !entry.end || endAt.getTime() === entry.end.getTime()) return;
    const endValue = endAt.toISOString();
    const optimistic = entryFromRow(field, {id: entry.id, name: entry.name, version: entry.version, [VALUE_KEY]: entry.value, [END_KEY]: endValue});
    if (!optimistic) return;
    setError('');
    setMoving(entry.id);
    replace(entry.id, optimistic);
    const generation = loadGeneration.current;
    const settle = (next: CalendarEntry) => { if (loadGeneration.current === generation) replace(entry.id, next); };
    try {
      // Only the end changes; the start is left as it is.
      const saved = await client.updateRecord(object.apiName, entry.id, entry.version, {[end.apiName]: endValue});
      const savedValue = saved.values[field.apiName];
      const savedEnd = saved.values[end.apiName];
      const next = entryFromRow(field, {id: saved.id, name: saved.name, version: saved.version, [VALUE_KEY]: typeof savedValue === 'string' ? savedValue : entry.value, [END_KEY]: typeof savedEnd === 'string' ? savedEnd : endValue}) ?? optimistic;
      settle(next);
      setAnnouncement(t.accessibleName('objects.calendar.resized', {name: next.name, when: moment(next)}));
    } catch (reason) {
      settle(entry);
      setError(moveProblem(t, reason, entry.name, object, end.label, 'resize'));
    } finally {
      setMoving(null);
    }
  };

  /**
   * Where the pointer is on the start day's hour rows, in local-clock hours.
   * The start cell is measured again each time, so scrolling the grid or the
   * page while dragging still reads the hour under the pointer.
   */
  const pointerHours = (event: PointerEvent<HTMLElement>) => {
    const drag = resizeDrag.current;
    if (!drag) return undefined;
    const rect = drag.cell.getBoundingClientRect();
    return rect.height > 0 ? drag.firstRow + (event.clientY - rect.top) / rect.height : undefined;
  };

  const resizeHandle = (entry: CalendarEntry, day: Date, active: boolean) => <button type="button" className="record-calendar__resize" tabIndex={active ? 0 : -1} disabled={moving !== null}
    aria-label={t.accessibleName('objects.calendar.resize', {name: entry.name})} title={t('objects.calendar.resize_hint')} aria-keyshortcuts="ArrowUp ArrowDown Enter Escape"
    onPointerDown={event => {
      const cell = event.currentTarget.closest<HTMLElement>('td[data-hour]');
      if (event.button !== 0 || !cell || !entry.end) return;
      event.preventDefault();
      event.stopPropagation();
      resizeDrag.current = {entry, day, startY: event.clientY, cell, firstRow: Number(cell.dataset.hour)};
      event.currentTarget.setPointerCapture?.(event.pointerId);
      setResizing({id: entry.id, end: entry.end});
    }}
    onPointerMove={event => {
      const hours = pointerHours(event);
      if (hours !== undefined) setResizing({id: entry.id, end: resizedEnd(entry, hours, day)});
    }}
    onPointerUp={event => {
      const drag = resizeDrag.current;
      const hours = pointerHours(event);
      resizeDrag.current = null;
      setResizing(null);
      // A press without a drag changes nothing.
      if (drag && hours !== undefined && Math.abs(event.clientY - drag.startY) > 2) void resize(drag.entry, resizedEnd(drag.entry, hours, drag.day));
    }}
    onPointerCancel={() => { resizeDrag.current = null; setResizing(null); }}
    onKeyDown={event => {
      const current = resizing?.id === entry.id ? resizing.end : entry.end;
      if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
        const next = nudgedEnd({at: entry.at, end: current}, event.key === 'ArrowUp' ? -1 : 1, day);
        if (next) setResizing({id: entry.id, end: next});
      } else if (event.key === 'Enter' || event.key === ' ') {
        setResizing(null);
        if (current) void resize(entry, current);
      } else if (event.key === 'Escape') {
        setResizing(null);
      } else return;
      // The grid's own arrow keys move between cells; here they change the end.
      event.preventDefault();
      event.stopPropagation();
    }}
    onBlur={() => { if (!resizeDrag.current) setResizing(current => current?.id === entry.id ? null : current); }} />;

  const newAt = (day: Date, hour?: number) => {
    if (!creatable) return;
    const value = slotValue(field, day, hour);
    // A new entry with an end the member may set ends an hour after it starts, or on the same day.
    const endValue = end && canEditField(end) ? field.type === 'date' ? value : new Date(new Date(value).getTime() + 3_600_000).toISOString() : undefined;
    onNew(end && endValue ? {[field.apiName]: {value, label: value}, [end.apiName]: {value: endValue, label: endValue}} : {[field.apiName]: {value, label: value}});
  };

  const onGridKey = (event: KeyboardEvent<HTMLElement>) => {
    const target = event.target as HTMLElement;
    const cell = target.closest<HTMLElement>('[data-cell]');
    const day = cell ? parseDayKey(cell.dataset.day ?? '') : undefined;
    if (!cell || !day) return;
    const hour = cell.dataset.hour ? Number(cell.dataset.hour) : undefined;
    // Left and right follow the page: in a right-to-left page, left is the next day.
    const forward = cell.closest('[dir]')?.getAttribute('dir') === 'rtl' ? -1 : 1;
    let nextDay = day;
    let nextHour = hour;
    switch (event.key) {
      case 'ArrowLeft': nextDay = addDays(day, -forward); break;
      case 'ArrowRight': nextDay = addDays(day, forward); break;
      case 'ArrowUp':
        if (hour !== undefined) nextHour = Math.max(0, hour - 1);
        else if (view === 'month') nextDay = addDays(day, -7);
        else return;
        break;
      case 'ArrowDown':
        if (hour !== undefined) nextHour = Math.min(23, hour + 1);
        else if (view === 'month') nextDay = addDays(day, 7);
        else return;
        break;
      case 'Home': nextDay = startOfWeek(day, firstDay); break;
      case 'End': nextDay = addDays(startOfWeek(day, firstDay), 6); break;
      case 'PageUp': nextDay = shiftAnchor(view, day, -1); break;
      case 'PageDown': nextDay = shiftAnchor(view, day, 1); break;
      case 'Enter':
      case ' ':
        if (target !== cell) return;
        event.preventDefault();
        newAt(day, hour);
        return;
      default: return;
    }
    event.preventDefault();
    const key = dayKey(nextDay);
    const changesMonth = view === 'month' && nextDay.getMonth() !== anchor.getMonth() && (event.key === 'PageUp' || event.key === 'PageDown');
    if (!shownKeys.has(key) || changesMonth) setAnchor(nextDay);
    setFocus({day: key, hour: nextHour});
    focusPending.current = true;
  };

  /** Drop handlers for one cell; a drop saves the move, keeping the time unless the cell is an hour. */
  const dropProps = (day: Date, hour?: number) => {
    const key = cellKey(dayKey(day), hour);
    return {
      'data-drop': dragging && dropTarget === key ? 'true' : undefined,
      onDragOver: (event: DragEvent) => { if (!dragging) return; event.preventDefault(); event.dataTransfer.dropEffect = 'move'; if (dropTarget !== key) setDropTarget(key); },
      onDrop: (event: DragEvent) => {
        event.preventDefault();
        const entry = dragging;
        setDragging(null);
        setDropTarget('');
        if (!entry) return;
        const from = dragDay.current;
        dragDay.current = null;
        if (from && continues(entry, from)) {
          const days = Math.round((startOfDay(day).getTime() - startOfDay(from).getTime()) / 86_400_000);
          void move(entry, movedValue(field, entry, addDays(startOfDay(entry.at), days)));
        } else void move(entry, movedValue(field, entry, day, hour));
      },
    };
  };

  // The entry as saved, not as a resize in progress shows it: its end
  // picks the piece that holds the handle, which stays put during the drag.
  const saved = (entry: CalendarEntry) => loaded.find(item => item.id === entry.id) ?? entry;
  const entryItem = (entry: CalendarEntry, active: boolean, day: Date, place?: {lane: number; lanes: number}) => <li key={entry.id} className="record-calendar__entry" data-all-day={entry.allDay || undefined}
    data-continues={continues(entry, day) || undefined}
    data-span={place ? hoursCovered(entry, day) : undefined}
    style={place ? {'--calendar-span': hoursCovered(entry, day), '--calendar-offset': timedPlace(entry, day).offset, '--calendar-length': timedPlace(entry, day).length, '--calendar-lane': place.lane, '--calendar-lanes': place.lanes} as CSSProperties : undefined}
    draggable={editable && moving === null && !compact && resizing === null} aria-busy={moving === entry.id || undefined} data-dragging={dragging?.id === entry.id || undefined}
    onDragStart={event => { event.dataTransfer.effectAllowed = 'move'; event.dataTransfer.setData('text/plain', entry.id); dragDay.current = day; setDragging(entry); }}
    onDragEnd={() => { dragDay.current = null; setDragging(null); setDropTarget(''); }}>
    <button type="button" className="record-calendar__open" title={entry.name} tabIndex={active ? 0 : -1} onClick={() => onOpen(entry.id)}>
      {shownTime(entry, day) && <span className="record-calendar__time">{shownTime(entry, day)}</span>}
      <span className="record-calendar__name" dir="auto">{entry.name}</span>
    </button>
    {editable && <IconButton className="record-calendar__move" variant="quiet" tabIndex={active ? 0 : -1} disabled={moving !== null} label={t.accessibleName('objects.calendar.move_entry', {name: entry.name})} icon={<ArrowsOutCardinal aria-hidden="true" />} onClick={() => setMoveDialog(entry)} />}
    {place && editable && saved(entry).end && endsOn(saved(entry), day) && resizeHandle(saved(entry), day, active)}
  </li>;

  const newButton = (day: Date, active: boolean, hour?: number) => creatable && <IconButton className="record-calendar__new" variant="quiet" tabIndex={active ? 0 : -1}
    label={hour === undefined ? t.accessibleName('objects.calendar.new_on_day', {object: object.label.toLowerCase(), day: formats.longDay(day)}) : t.accessibleName('objects.calendar.new_on_day_hour', {object: object.label.toLowerCase(), day: formats.longDay(day), hour: formatHour(hour)})}
    icon={<Plus aria-hidden="true" />} onClick={() => newAt(day, hour)} />;

  const cellProps = (day: Date, hour?: number) => {
    const key = dayKey(day);
    const active = key === activeDay && hour === activeHour;
    return {
      active,
      props: {
        role: 'gridcell',
        tabIndex: active ? 0 : -1,
        'data-cell': cellKey(key, hour),
        'data-day': key,
        'data-hour': hour,
        'aria-current': key === dayKey(today) ? 'date' as const : undefined,
        onFocus: () => { if (!active) setFocus({day: key, hour}); },
        ...dropProps(day, hour),
      },
    };
  };

  const monthGrid = () => {
    const weeks: Date[][] = [];
    for (let index = 0; index < range.days.length; index += 7) weeks.push(range.days.slice(index, index + 7));
    return <table ref={gridRef} className="record-calendar__grid record-calendar__grid--month" role="grid" aria-labelledby={titleId} onKeyDown={onGridKey}>
      <thead><tr>{range.days.slice(0, 7).map(day => <th key={dayKey(day)} scope="col" role="columnheader"><abbr title={formats.weekdayLong(day)}>{formats.weekdayShort(day)}</abbr></th>)}</tr></thead>
      <tbody>{weeks.map(week => <tr key={dayKey(week[0] ?? range.start)}>{week.map(day => {
        const {active, props} = cellProps(day);
        const list = byDay.get(dayKey(day)) ?? [];
        const extra = list.length - MONTH_CELL_ENTRIES;
        return <td key={dayKey(day)} {...props} className="record-calendar__cell" data-outside={day.getMonth() !== anchor.getMonth() || undefined}>
          <div className="record-calendar__cell-head">
            <span className="record-calendar__day-number" aria-hidden="true">{formats.dayNumber(day)}</span>
            <span className="sr-only">{dayLabel(day, list.length)}</span>
            {newButton(day, active)}
          </div>
          {list.length > 0 && <ul className="record-calendar__entries">{list.slice(0, extra > 0 ? MONTH_CELL_ENTRIES - 1 : MONTH_CELL_ENTRIES).map(entry => entryItem(entry, active, day))}</ul>}
          {extra > 0 && <button type="button" className="record-calendar__more" tabIndex={active ? 0 : -1} aria-label={t.accessibleName('objects.calendar.more_on_day', {count: list.length, day: formats.longDay(day)})} onClick={() => { setWideView('day'); go(day); }}>{t('objects.calendar.more', {count: extra + 1})}</button>}
        </td>;
      })}</tr>)}</tbody>
    </table>;
  };

  const timeGrid = () => {
    const hours = timed ? Array.from({length: 24}, (_, hour) => hour) : [undefined];
    // With ends, timed entries are drawn down the hours they cover, overlapping ones side by side.
    const lanes = timed && end ? new Map(range.days.map(day => [dayKey(day), timedLanes(byDay.get(dayKey(day)) ?? [], day)])) : undefined;
    return <div className="record-calendar__scroll" ref={scrollRef} data-timed={timed || undefined}>
      <table ref={gridRef} className={`record-calendar__grid record-calendar__grid--${view}`} role="grid" aria-labelledby={titleId} onKeyDown={onGridKey} data-spans={lanes ? true : undefined}>
        <thead><tr>
          <th scope="col" className="record-calendar__corner"><span className="sr-only">{t(timed ? 'objects.calendar.time' : 'objects.calendar.day')}</span></th>
          {range.days.map(day => <th key={dayKey(day)} scope="col" role="columnheader" aria-current={dayKey(day) === dayKey(today) ? 'date' : undefined}>
            <span className="record-calendar__weekday">{formats.weekdayShort(day)}</span> <span className="record-calendar__column-date">{formats.dayNumber(day)}</span>
          </th>)}
        </tr></thead>
        <tbody>{hours.map(hour => <tr key={hour ?? 'all'} data-hour={hour}>
          <th scope="row" role="rowheader" className="record-calendar__hour">{hour === undefined ? t('objects.calendar.all_day') : formatHour(hour)}</th>
          {range.days.map(day => {
            const {active, props} = cellProps(day, hour);
            const list = (byDay.get(dayKey(day)) ?? []).filter(entry => hour === undefined || firstHour(entry, day) === hour);
            return <td key={dayKey(day)} {...props} className="record-calendar__cell record-calendar__slot">
              <span className="sr-only">{dayLabel(day, list.length, hour)}</span>
              {list.length > 0 && <ul className="record-calendar__entries">{list.map(entry => entryItem(entry, active, day, lanes?.get(dayKey(day))?.get(entry.id)))}</ul>}
              {newButton(day, active, hour)}
            </td>;
          })}
        </tr>)}</tbody>
      </table>
    </div>;
  };

  const agenda = () => {
    const selected = shownKeys.has(focus.day) ? focus.day : activeDay;
    const empty = load.status === 'ready' && entries.length === 0;
    const days = range.days.filter(day => dayKey(day) === selected || (!empty && (byDay.get(dayKey(day))?.length ?? 0) > 0));
    return <>
      <div className="record-calendar__strip" role="group" aria-label={t('objects.calendar.days')}>
        {range.days.map(day => {
          const key = dayKey(day);
          const count = byDay.get(key)?.length ?? 0;
          return <button key={key} type="button" className="record-calendar__strip-day" aria-pressed={key === selected} aria-current={key === dayKey(today) ? 'date' : undefined}
            aria-label={dayLabel(day, count)}
            onClick={() => { setFocus({day: key}); document.getElementById(`agenda-${object.keyPrefix}-${key}`)?.scrollIntoView?.({block: 'nearest'}); }}>
            <span className="record-calendar__weekday" aria-hidden="true">{formats.weekdayNarrow(day)}</span>
            <span className="record-calendar__column-date" aria-hidden="true">{formats.dayNumber(day)}</span>
            {count > 0 && <span className="record-calendar__dot" aria-hidden="true" />}
          </button>;
        })}
      </div>
      {empty && <EmptyState title={t.rich('objects.calendar.empty_week', {objects: quote(objects)})} description={emptyDescription()} />}
      <div className="record-calendar__agenda">
        {days.map(day => {
          const key = dayKey(day);
          const list = byDay.get(key) ?? [];
          return <section key={key} id={`agenda-${object.keyPrefix}-${key}`} className="record-calendar__agenda-day" aria-labelledby={`agenda-${object.keyPrefix}-${key}-title`} data-selected={key === selected || undefined}>
            <h3 id={`agenda-${object.keyPrefix}-${key}-title`}>{formats.longDay(day)}{key === dayKey(today) && <span className="record-calendar__today-tag">{t('objects.calendar.today')}</span>}</h3>
            {list.length === 0 ? <p className="record-calendar__nothing">{t('objects.calendar.nothing')}</p> : <ul className="record-calendar__entries">{list.map(entry => entryItem(entry, true, day))}</ul>}
            {creatable && key === selected && <Button size="small" variant="secondary" onClick={() => newAt(day)}><span>{t.rich('objects.calendar.new_this_day', {object: quote(object.label.toLowerCase())})}</span></Button>}
          </section>;
        })}
      </div>
    </>;
  };

  function emptyDescription() {
    return creatable ? t('objects.calendar.empty_create') : t.rich('objects.calendar.empty_read', {objects: quote(object.pluralLabel), field: quote(field?.label.toLowerCase() ?? '')});
  }

  let body: ReactNode;
  if (load.status === 'loading') body = <Skeleton label={t.accessibleName('objects.calendar.loading', {objects, period: title})} lines={4} />;
  else if (load.status === 'denied') body = <Alert variant="warning" title={t('objects.load.denied_title')}>{t.rich('objects.calendar.denied', {objects: quote(objects)})}</Alert>;
  else if (load.status === 'local') body = <Alert variant="info" title={t('objects.calendar.local_title')}>{t('objects.calendar.local')}</Alert>;
  else if (load.status === 'unavailable') body = <div className="object-page__state"><Alert variant="danger" title={t('objects.calendar.failed_title')}>{t('common.try_again_soon')}</Alert><Button variant="secondary" onClick={() => setAttempt(value => value + 1)}>{t('common.try_again')}</Button></div>;
  else body = <>
    {load.value.truncated && <Alert variant="warning" title={t.rich('objects.calendar.truncated_title', {count: CALENDAR_MAX_ENTRIES, objects: quote(objects)})}>{t('objects.calendar.truncated')}</Alert>}
    {view !== 'agenda' && entries.length === 0 && <div className="record-calendar__empty" role="status"><p>{t.rich(view === 'month' ? 'objects.calendar.empty_month' : view === 'week' ? 'objects.calendar.empty_week' : 'objects.calendar.empty_day', {objects: quote(objects)})}</p><p>{emptyDescription()}</p></div>}
    {view === 'month' ? monthGrid() : view === 'agenda' ? agenda() : timeGrid()}
  </>;

  const step = view === 'month' ? {previous: t('objects.calendar.previous_month'), next: t('objects.calendar.next_month')} : view === 'day' ? {previous: t('objects.calendar.previous_day'), next: t('objects.calendar.next_day')} : {previous: t('objects.calendar.previous_week'), next: t('objects.calendar.next_week')};
  return <section className="record-calendar" aria-label={t.accessibleName('objects.calendar.region', {objects: object.pluralLabel, field: field.label.toLowerCase()})} data-view={view}>
    <div className="record-calendar__toolbar">
      <div className="record-calendar__nav">
        <Button size="small" variant="secondary" onClick={() => go(today)}>{t('objects.calendar.today')}</Button>
        {/* The arrows point the way the page reads; CSS mirrors them right to left. */}
        <IconButton className="record-calendar__step" label={step.previous} icon={<CaretLeft aria-hidden="true" />} onClick={() => go(shiftAnchor(view, anchor, -1))} />
        <IconButton className="record-calendar__step" label={step.next} icon={<CaretRight aria-hidden="true" />} onClick={() => go(shiftAnchor(view, anchor, 1))} />
        <h2 id={titleId} className="record-calendar__title" aria-live="polite">{title}</h2>
      </div>
      <div className="record-calendar__options">
        {fields.length > 1 && <Select label={t('objects.calendar.date_field')} value={field.apiName} onChange={event => chooseField(event.target.value)}>
          {fields.map(item => <option key={item.apiName} value={item.apiName}>{item.label}</option>)}
        </Select>}
        {!compact && <div className="object-view-switch" role="group" aria-label={t('objects.calendar.range_group')}>
          {(['month', 'week', 'day'] as const).map(item => <Button key={item} type="button" size="small" variant={view === item ? 'secondary' : 'quiet'} aria-pressed={view === item} onClick={() => chooseView(item)}>{t(rangeNames[item])}</Button>)}
        </div>}
      </div>
    </div>
    {field.type === 'date_time' && <p className="object-page__hint">{zone ? t.rich('objects.calendar.time_zone', {zone: quote(zone)}) : t('objects.calendar.time_zone_unknown')}</p>}
    {!editable && <p className="object-page__hint">{t.rich('objects.calendar.read_only', {field: quote(field.label)})}</p>}
    <div className="sr-only" aria-live="polite">{announcement}</div>
    {error && <Alert variant="danger" title={error} />}
    {body}
    {moveDialog && <MoveDialog field={field} end={end} entry={moveDialog} onClose={() => setMoveDialog(null)} onMove={async value => {
      const problem = await move(moveDialog, value, true);
      if (!problem) setMoveDialog(null);
      return problem;
    }} />}
  </section>;
}

/** The keyboard and touch way to move an entry: a date (and time) input, saved as one update. */
function MoveDialog({field, end, entry, onClose, onMove}: {field: ObjectField; end?: ObjectField; entry: CalendarEntry; onClose: () => void; onMove: (value: string) => Promise<string>}) {
  const t = useT();
  const shown = inputValue(field, entry);
  const [text, setText] = useState(shown);
  const [problem, setProblem] = useState('');
  const [saving, setSaving] = useState(false);
  const zone = zoneName();
  const submit = async () => {
    // Unchanged, the entry keeps its value to the microsecond, and nothing is sent.
    const value = text === shown ? entry.value : valueFromInput(field, text, entry);
    if (!value) { setProblem(t(field.type === 'date' ? 'objects.rows.enter_date' : 'objects.rows.enter_date_time')); return; }
    setSaving(true);
    setProblem('');
    const result = await onMove(value);
    // The dialog closes on success, so only a refusal updates it.
    if (result) { setProblem(result); setSaving(false); }
  };
  return <Modal title={t.rich('objects.calendar.move_title', {name: quote(entry.name)})} onClose={onClose} busy={saving}>
    <form className="object-form record-calendar__move-form" onSubmit={event => { event.preventDefault(); void submit(); }}>
      {problem && <Alert variant="danger" title={problem} />}
      <TextField label={field.label} type={field.type === 'date' ? 'date' : 'datetime-local'} required value={text} onChange={event => setText(event.target.value)}
        description={field.type === 'date_time' && zone ? t('objects.calendar.input_zone', {zone}) : undefined} />
      {end && entry.end && <p className="object-page__hint">{t.rich('objects.calendar.end_moves', {end: quote(end.label)})}</p>}
      <div className="object-page__actions">
        <Button type="submit" loading={saving}>{t('objects.calendar.move')}</Button>
        <Button type="button" variant="secondary" disabled={saving} onClick={onClose}>{t('common.cancel')}</Button>
      </div>
    </form>
  </Modal>;
}

const cellKey = (day: DayKey, hour?: number) => hour === undefined ? day : `${day}|${hour}`;

function zoneName(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone ?? '';
  } catch {
    return '';
  }
}

function failedLoad(error: unknown): Load {
  if (error instanceof ObjectsApiError && error.localUnavailable) return {status: 'local'};
  if (error instanceof ObjectsApiError && (error.reason === 'denied' || error.reason === 'missing')) return {status: 'denied'};
  return {status: 'unavailable'};
}

/** The API's reason a move was refused, in the member's words; validation details are the API's own. */
export function moveProblem(t: (id: MessageId, values?: MessageValues) => string, reason: unknown, name: string, object: ObjectDescription, fieldLabel: string, kind: 'move' | 'resize' = 'move'): string {
  const resize = kind === 'resize';
  if (reason instanceof ObjectsApiError) {
    if (reason.reason === 'conflict') return t(resize ? 'objects.calendar.resize_conflict' : 'objects.calendar.conflict', {name});
    if (reason.reason === 'invalid') return reason.issues.map(issue => fieldIssueMessage(issue, object, t)).filter(Boolean).join(' ') || t('objects.calendar.needs_values', {name, field: fieldLabel.toLowerCase()});
    if (reason.reason === 'denied') return t(resize ? 'objects.calendar.resize_denied' : 'objects.calendar.move_denied', {name});
  }
  // Any other error's text is the engine's or the network's, not words for the member.
  return t(resize ? 'objects.calendar.resize_failed' : 'objects.calendar.move_failed', {name});
}

/** The field and range a member last chose for an object's calendar on this device; a convenience, so a storage failure means the defaults. */
function storedCalendar(key: string): {field?: string; view: WideView} {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(key) ?? '{}');
    const record = typeof parsed === 'object' && parsed !== null ? parsed as Record<string, unknown> : {};
    const view = record.view === 'week' || record.view === 'day' ? record.view : 'month';
    return {field: typeof record.field === 'string' ? record.field : undefined, view};
  } catch {
    return {view: 'month'};
  }
}

function rememberCalendar(key: string, choice: {field: string; view: WideView}) {
  try {
    window.localStorage.setItem(key, JSON.stringify(choice));
  } catch {
    // Not remembered: the choice still holds until the page changes.
  }
}
