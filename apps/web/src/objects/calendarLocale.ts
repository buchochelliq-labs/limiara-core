// The calendar's locale (#357): the first day of the week, names and formats
// come from the member's locale through Intl, and every sentence the view
// shows is a whole message with named values, ready for translation. Counts
// choose their plural form with Intl.PluralRules.

/** A day of the week as `Date#getDay` counts it: 0 is Sunday, 6 Saturday. */
export type Weekday = 0 | 1 | 2 | 3 | 4 | 5 | 6;

/** The member's locale: the browser's, which the web already formats every date with. */
export function memberLocale(): string {
  if (typeof navigator !== 'undefined' && navigator.language) return navigator.language;
  return new Intl.DateTimeFormat().resolvedOptions().locale;
}

/** The locale if Intl accepts it; else the member's, else the engine's default. */
export function usableLocale(locale: string): string {
  for (const candidate of [() => locale, memberLocale]) {
    try {
      const [canonical] = Intl.getCanonicalLocales(candidate());
      if (canonical) return canonical;
    } catch {
      // Refused: try the next.
    }
  }
  return new Intl.DateTimeFormat().resolvedOptions().locale;
}

// Regions whose weeks start on Sunday or Saturday (CLDR's `firstDay`), for engines without Intl week info; elsewhere Monday.
const sundayRegions = new Set(['AG', 'AS', 'BD', 'BR', 'BS', 'BT', 'BW', 'BZ', 'CA', 'CN', 'CO', 'DM', 'DO', 'ET', 'GT', 'GU', 'HK', 'HN', 'ID', 'IL', 'IN', 'JM', 'JP', 'KE', 'KH', 'KR', 'LA', 'MH', 'MM', 'MO', 'MT', 'MX', 'MZ', 'NI', 'NP', 'PA', 'PE', 'PH', 'PK', 'PR', 'PT', 'PY', 'SA', 'SG', 'SV', 'TH', 'TT', 'TW', 'UM', 'US', 'VE', 'VI', 'WS', 'YE', 'ZA', 'ZW']);
const saturdayRegions = new Set(['AE', 'AF', 'BH', 'DJ', 'DZ', 'EG', 'IQ', 'IR', 'JO', 'KW', 'LY', 'OM', 'QA', 'SD', 'SY']);

type WeekInfo = {firstDay?: number};
type LocaleWithWeek = Intl.Locale & {getWeekInfo?: () => WeekInfo; weekInfo?: WeekInfo};

/** The first day of the locale's week: Intl's week info where the engine has it, else CLDR's by region. */
export function firstDayOfWeek(locale: string): Weekday {
  try {
    const intl = new Intl.Locale(locale) as LocaleWithWeek;
    const info = typeof intl.getWeekInfo === 'function' ? intl.getWeekInfo() : intl.weekInfo;
    // Intl counts 1 (Monday) to 7 (Sunday).
    if (info && typeof info.firstDay === 'number' && info.firstDay >= 1 && info.firstDay <= 7) return (info.firstDay % 7) as Weekday;
    const region = intl.maximize().region ?? '';
    return sundayRegions.has(region) ? 0 : saturdayRegions.has(region) ? 6 : 1;
  } catch {
    return 1;
  }
}

/** The calendar's messages. Values in braces are filled in whole; plural messages choose a form by count. */
const messages = {
  entries: {one: '{count} entry', other: '{count} entries'},
  more: {one: '{count} more', other: '{count} more'},
  dayWithEntries: '{day}, {entries}',
  dayAtHour: '{day}, {hour}',
  dayAtHourWithEntries: '{day}, {hour}, {entries}',
  moreOnDay: 'Show all {entries} on {day}',
  newOnDay: 'New {object} on {day}',
  newOnDayAtHour: 'New {object} on {day} at {hour}',
  newThisDay: 'New {object} on this day',
  moveEntry: 'Move {name} to…',
  moveTitle: 'Move {name}',
  moved: '{name} moved to {when}.',
  dayAt: '{day} at {time}',
  untilDay: '{start} to {end}',
  untilShort: 'to {end}',
  timeRange: '{start} – {end}',
  endMoves: '{end} moves with it, so the length stays the same.',
  resizeEntry: 'Change when {name} ends',
  resizeHint: 'Drag, or press the up and down arrow keys and then Enter, to change when it ends.',
  resized: '{name} now runs {when}.',
  resizeConflict: '{name} changed since the calendar loaded, so when it ends was not changed. Reload the calendar and try again.',
  resizeDenied: 'You do not have permission to change when {name} ends.',
  resizeFailed: 'When {name} ends could not be changed.',
  today: 'Today',
  todayTag: 'Today',
  previousMonth: 'Previous month',
  nextMonth: 'Next month',
  previousWeek: 'Previous week',
  nextWeek: 'Next week',
  previousDay: 'Previous day',
  nextDay: 'Next day',
  month: 'Month',
  week: 'Week',
  day: 'Day',
  rangeGroup: 'Calendar range',
  dateField: 'Date field',
  days: 'Days',
  time: 'Time',
  dayColumn: 'Day',
  allDay: 'All day',
  region: '{objects} by {field}',
  loading: 'Loading {objects} for {period}',
  deniedTitle: 'Permission needed',
  denied: 'You do not have permission to see {objects} on a calendar. Ask a workspace administrator to review your access.',
  localTitle: 'Not available in this workspace',
  local: 'This device does not offer the calendar here yet. The table lists the same records.',
  failedTitle: 'The calendar could not be loaded',
  failed: 'Try again in a moment.',
  retry: 'Try again',
  truncatedTitle: 'Only the first {count} {objects} are shown.',
  truncated: 'Choose a shorter view or search to see the rest.',
  emptyMonth: 'No {objects} this month.',
  emptyWeek: 'No {objects} this week.',
  emptyDay: 'No {objects} on this day.',
  emptyCreate: 'Choose + on a day to add one.',
  emptyRead: '{objects} you can see appear here on their {field}.',
  nothing: 'Nothing on this day.',
  timeZone: 'Times are in your time zone, {zone}.',
  timeZoneUnknown: 'Times are in your time zone.',
  readOnly: '{field} is read-only for you, so entries cannot be moved.',
  inputZone: 'In your time zone, {zone}.',
  move: 'Move',
  cancel: 'Cancel',
  enterDate: 'Enter a date.',
  enterDateTime: 'Enter a date and time.',
  invalidDate: 'Choose a valid date.',
  conflict: '{name} changed since the calendar loaded, so it was not moved. Reload the calendar and try again.',
  needsValues: '{name} needs other values before its {field} can change. Open it to edit them.',
  moveDenied: 'You do not have permission to move {name}.',
  moveFailed: '{name} could not be moved.',
  range: '{start} – {end}',
} as const;

type Plural = {one: string; other: string} & Partial<Record<Intl.LDMLPluralRule, string>>;
export type MessageKey = {[K in keyof typeof messages]: (typeof messages)[K] extends string ? K : never}[keyof typeof messages];
export type PluralKey = {[K in keyof typeof messages]: (typeof messages)[K] extends string ? never : K}[keyof typeof messages];

function fill(template: string, values: Record<string, string | number>, locale: string): string {
  return template.replace(/\{(\w+)\}/g, (whole, name: string) => {
    const value = values[name];
    if (value === undefined) return whole;
    return typeof value === 'number' ? new Intl.NumberFormat(locale).format(value) : value;
  });
}

/** A message in the member's words, with its values filled in. */
export function message(locale: string, key: MessageKey, values: Record<string, string | number> = {}): string {
  return fill(messages[key], values, locale);
}

/** A counted message in the plural form the locale gives the count. */
export function plural(locale: string, key: PluralKey, count: number): string {
  const forms: Plural = messages[key];
  let category: Intl.LDMLPluralRule = 'other';
  try {
    category = new Intl.PluralRules(locale).select(count);
  } catch {
    // An unknown locale counts in the default form.
  }
  return fill(forms[category] ?? forms.other, {count}, locale);
}
