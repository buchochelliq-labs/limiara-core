/**
 * The format locale (ADR 0042 §7) for code that formats outside React's
 * context, such as data helpers: the provider keeps it current, and every
 * render after a language change reads the new one. Formats come from
 * `Intl` with this locale, never from a fixed one.
 */
let activeFormatLocale = 'en';

export function setActiveFormatLocale(locale: string): void {
  activeFormatLocale = locale;
}

export function formatLocale(): string {
  return activeFormatLocale;
}
