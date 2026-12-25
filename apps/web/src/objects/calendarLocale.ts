// The calendar's locale (#357): the first day of the week, names and formats
// come from the member's format locale (ADR 0042 §7) through Intl. What the
// view says is in the catalogues, under `objects.calendar`.

import {firstDays} from 'virtual:limiara-locales';
import {formatLocale} from '../i18n/format';

/** A day of the week as `Date#getDay` counts it: 0 is Sunday, 6 Saturday. */
export type Weekday = 0 | 1 | 2 | 3 | 4 | 5 | 6;

/** The locale if Intl accepts it; else the member's, else the engine's default. */
export function usableLocale(locale: string): string {
  for (const candidate of [() => locale, formatLocale]) {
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

/**
 * The first day of the week: the one the shown language's catalogue states
 * (ADR 0042 §7), else the locale's, from Intl's week info where the engine
 * has it and CLDR's by region where it does not.
 */
export function firstDayOfWeek(locale: string, language?: string): Weekday {
  if (language !== undefined && Object.hasOwn(firstDays, language)) return ((firstDays[language] ?? 1) % 7) as Weekday;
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
