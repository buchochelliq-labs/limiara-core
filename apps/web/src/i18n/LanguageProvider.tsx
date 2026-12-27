/**
 * The shell's language (ADR 0042 §1, §2, §7): resolves it, loads its
 * catalogue chunk, applies it at once without a reload, and sets the
 * document's `lang` and `dir`.
 */
import React, {useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState} from 'react';
import {TYPE, type MessageFormatElement} from '@formatjs/icu-messageformat-parser';
import {createIntl, createIntlCache, RawIntlProvider, type IntlShape} from 'react-intl';
import {languages, loaders, preview, pseudoLocales, selectable, sourceLanguage, sourceMessages, type CompiledMessages} from 'virtual:limiara-locales';
import {directionOf, formatLocaleFor, resolveLanguage} from './languages';
import type {MessageId} from './messages';
import {readLanguageChoice, writeLanguageChoice} from './storage';
import {setActiveFormatLocale} from './format';
import {setRequestLanguage} from './request';

/** Every language this build can resolve to: shipped catalogues, then pseudo-locales in development and test builds. */
export const availableLanguages: readonly string[] = [...languages, ...pseudoLocales];
export const selectableLanguages: readonly string[] = selectable;
/** The selectable languages offered before their review (ADR 0042 §10), marked as previews in Settings. */
export const previewLanguages: readonly string[] = preview;

export type LanguageState = {
  intl: IntlShape;
  /** The resolved language, a shipped tag. */
  language: string;
  /** The language the system would give without the member's choice. */
  systemLanguage: string;
  /** The member's in-app choice, or null for the system language. */
  choice: string | null;
  formatLocale: string;
  direction: 'ltr' | 'rtl';
  /** Changes the member's choice; null goes back to the system language. */
  setChoice: (tag: string | null) => void;
  /**
   * The language being loaded, or the one that could not be loaded; null
   * once the shown language is the resolved one. Until it loads, the
   * shell stays in the language it shows.
   */
  pending: {language: string; failed: boolean} | null;
  /** Tries again to load a language that could not be loaded. */
  retry: () => void;
};

const cache = createIntlCache();

function onError(error: {code?: string; message: string}) {
  // A missing message already falls back to the source; development builds say so.
  if (import.meta.env.DEV && import.meta.env.MODE !== 'test') console.warn(`[i18n] ${error.message}`);
}

export function createShellIntl(language: string, messages: CompiledMessages, formatLocale: string): IntlShape {
  return createIntl({locale: formatLocale, defaultLocale: sourceLanguage, messages: {...sourceMessages, ...messages} as Record<MessageId, CompiledMessages[string]>, onError, textComponent: React.Fragment}, cache);
}

const sourceIntl = createShellIntl(sourceLanguage, {}, sourceLanguage);

/** A message in the source language, for code with no member to ask, and for tests. */
export function sourceText(id: MessageId, values?: MessageValues): string {
  return formatText(sourceIntl, id, values);
}

let activeIntl = sourceIntl;

/**
 * A message in the language the shell shows, for code that has no `t`
 * because it runs outside React's context, such as the data helpers that
 * write a field's value as text. Like `formatLocale`, the provider keeps
 * it current and every render after a language change reads the new one,
 * so do not keep its result in state or in a module constant.
 */
export function activeText(id: MessageId, values?: MessageValues): string {
  return formatText(activeIntl, id, values);
}

/** `activeText` for a name that is never drawn, such as an `aria-label`: without isolation marks. */
export function activeAccessibleName(id: MessageId, values?: MessageValues): string {
  return formatAccessibleName(activeIntl, id, values);
}

const LanguageContext = React.createContext<LanguageState>({
  intl: sourceIntl,
  language: sourceLanguage,
  systemLanguage: sourceLanguage,
  choice: null,
  formatLocale: sourceLanguage,
  direction: 'ltr',
  setChoice: () => undefined,
  pending: null,
  retry: () => undefined,
});

const loaded = new Map<string, CompiledMessages>([[sourceLanguage, {}]]);

/** Loads a language's chunk from the fixed map; the source is always bundled. */
export async function loadMessages(language: string): Promise<CompiledMessages> {
  const known = loaded.get(language);
  if (known) return known;
  const loader = Object.prototype.hasOwnProperty.call(loaders, language) ? loaders[language] : undefined;
  if (!loader) return {};
  const messages = (await loader()).default;
  if (import.meta.env.DEV && import.meta.env.MODE !== 'test') {
    const missing = Object.keys(sourceMessages).filter(id => !(id in messages));
    if (missing.length) console.warn(`[i18n] ${language} lacks ${missing.length} messages, shown in ${sourceLanguage}: ${missing.join(', ')}`);
  }
  loaded.set(language, messages);
  return messages;
}

function preferredLanguages(): readonly string[] {
  if (typeof navigator === 'undefined') return [];
  const list = navigator.languages?.length ? navigator.languages : navigator.language ? [navigator.language] : [];
  return list;
}

export type InitialLanguage = {language: string; messages: CompiledMessages};

/** Resolves and loads the start language before the first render, so the shell never flashes another. */
export async function prepareLanguage(workspaceDefault?: string | null): Promise<InitialLanguage> {
  const language = resolveLanguage({choice: readLanguageChoice(), preferred: preferredLanguages(), workspaceDefault}, availableLanguages, sourceLanguage);
  try {
    return {language, messages: await loadMessages(language)};
  } catch {
    return {language: sourceLanguage, messages: {}};
  }
}

type ProviderProps = {
  children: React.ReactNode;
  /** The language resolved and loaded before the first render. */
  initial?: InitialLanguage;
  /**
   * The workspace's default language (§1). No server field carries it
   * yet, so the shell passes none; see docs/roadmap/README.md.
   */
  workspaceDefault?: string | null;
  /** The browser's preferred languages; read from `navigator` when omitted (tests pass them). */
  preferred?: readonly string[];
  /** Loads a language's messages; `loadMessages` when omitted (tests pass one that fails). */
  loadLanguage?: (language: string) => Promise<CompiledMessages>;
};

export function LanguageProvider({children, initial, workspaceDefault = null, preferred: givenPreferred, loadLanguage}: ProviderProps) {
  const [choice, setChoiceState] = useState<string | null>(() => readLanguageChoice());
  const [preferred, setPreferred] = useState<readonly string[]>(() => givenPreferred ?? preferredLanguages());
  useEffect(() => {
    if (givenPreferred) { setPreferred(givenPreferred); return; }
    const update = () => setPreferred(preferredLanguages());
    window.addEventListener('languagechange', update);
    return () => window.removeEventListener('languagechange', update);
  }, [givenPreferred]);

  const systemLanguage = resolveLanguage({preferred, workspaceDefault}, availableLanguages, sourceLanguage);
  const wanted = resolveLanguage({choice, preferred, workspaceDefault}, availableLanguages, sourceLanguage);
  const [shown, setShown] = useState<InitialLanguage>(() => initial ?? {language: sourceLanguage, messages: {}});
  const request = useRef(0);
  const [failed, setFailed] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const sequence = ++request.current;
    if (wanted === shown.language) { setFailed(null); return; }
    const known = loadLanguage ? undefined : loaded.get(wanted);
    if (known) { setShown({language: wanted, messages: known}); return; }
    setFailed(null);
    (loadLanguage ?? loadMessages)(wanted).then(messages => {
      if (sequence === request.current) setShown({language: wanted, messages});
    }, (error: unknown) => {
      // The shell stays in the language it shows, and Settings → Language says so and offers to try again.
      if (sequence !== request.current) return;
      setFailed(wanted);
      if (import.meta.env.DEV && import.meta.env.MODE !== 'test') console.error(`[i18n] ${wanted} could not be loaded`, error);
    });
  }, [wanted, shown.language, attempt, loadLanguage]);
  const retry = useCallback(() => setAttempt(value => value + 1), []);
  const pending = wanted === shown.language ? null : {language: wanted, failed: failed === wanted};

  const formatLocale = formatLocaleFor(shown.language, preferred, pseudoLocales);
  const direction = directionOf(shown.language);
  const intl = useMemo(() => createShellIntl(shown.language, shown.messages, formatLocale), [shown, formatLocale]);
  setActiveFormatLocale(formatLocale);
  setRequestLanguage(shown.language);
  activeIntl = intl;
  // Without a provider, `activeText` is the source's again, as `useT` is.
  useLayoutEffect(() => {
    activeIntl = intl;
    return () => { if (activeIntl === intl) activeIntl = sourceIntl; };
  }, [intl]);

  useLayoutEffect(() => {
    const root = document.documentElement;
    root.lang = shown.language;
    root.dir = direction;
  }, [shown.language, direction]);

  const setChoice = useCallback((tag: string | null) => {
    const next = tag && availableLanguages.includes(tag) ? tag : null;
    writeLanguageChoice(next);
    setChoiceState(next);
  }, []);

  const pendingLanguage = pending?.language ?? null;
  const pendingFailed = pending?.failed ?? false;
  const value = useMemo<LanguageState>(() => ({
    intl, language: shown.language, systemLanguage, choice, formatLocale, direction, setChoice, retry,
    pending: pendingLanguage === null ? null : {language: pendingLanguage, failed: pendingFailed},
  }), [intl, shown.language, systemLanguage, choice, formatLocale, direction, setChoice, retry, pendingLanguage, pendingFailed]);
  return <LanguageContext.Provider value={value}><RawIntlProvider value={intl}>{children}</RawIntlProvider></LanguageContext.Provider>;
}

export function useLanguage(): LanguageState {
  return useContext(LanguageContext);
}

export type MessageValues = Record<string, string | number | boolean | Date | null | undefined>;
export type RichValues = Record<string, React.ReactNode | ((chunks: React.ReactNode[]) => React.ReactNode)>;

type FormatMessage = (descriptor: {id: string}, values?: Record<string, unknown>) => string | React.ReactNode | Array<string | React.ReactNode>;

/** First strong isolate and pop directional isolate (Unicode Bidirectional Algorithm, UAX #9). */
const FSI = '\u2068';
const PDI = '\u2069';

const plainArgumentsOf = new WeakMap<MessageFormatElement[], ReadonlySet<string>>();

/**
 * The arguments a message shows as they are: `{name}`, but not a number,
 * date, plural or select argument, whose value the message formats or
 * matches against its closed set of cases.
 */
function plainArguments(message: MessageFormatElement[]): ReadonlySet<string> {
  const known = plainArgumentsOf.get(message);
  if (known) return known;
  const plain = new Set<string>();
  const formatted = new Set<string>();
  const walk = (elements: MessageFormatElement[]) => {
    for (const element of elements) {
      if (element.type === TYPE.argument) plain.add(element.value);
      else if (element.type === TYPE.number || element.type === TYPE.date || element.type === TYPE.time) formatted.add(element.value);
      else if (element.type === TYPE.plural || element.type === TYPE.select) {
        formatted.add(element.value);
        for (const option of Object.values(element.options)) walk(option.value);
      } else if (element.type === TYPE.tag) walk(element.children);
    }
  };
  walk(message);
  for (const name of formatted) plain.delete(name);
  plainArgumentsOf.set(message, plain);
  return plain;
}

/**
 * Wraps each string argument a message shows as it is in a first strong
 * isolate, so a name, a search or any text from outside the catalogue
 * keeps its own direction and cannot reorder the sentence around it, even
 * with a right-to-left override in it (§9). Elements and functions (rich
 * values), numbers, dates and select values pass unchanged.
 */
function isolated<Values extends Record<string, unknown>>(intl: IntlShape, id: MessageId, values: Values | undefined): Values | undefined {
  if (!values) return values;
  const message = (intl.messages as Record<string, unknown>)[id];
  if (!Array.isArray(message)) return values;
  const plain = plainArguments(message as MessageFormatElement[]);
  let result: Record<string, unknown> | undefined;
  for (const [name, value] of Object.entries(values)) {
    if (typeof value !== 'string' || !plain.has(name)) continue;
    result ??= {...values};
    result[name] = `${FSI}${value}${PDI}`;
  }
  return (result ?? values) as Values;
}

/** Formats a message as plain text, with its string arguments isolated. */
export function formatText(intl: IntlShape, id: MessageId, values?: MessageValues): string {
  return String((intl.formatMessage as FormatMessage)({id}, isolated(intl, id, values)));
}

/** Embeddings, overrides and isolates (U+202A–U+202E, U+2066–U+2069). */
const BIDI_CONTROLS = /[\u202A-\u202E\u2066-\u2069]/g;

/**
 * Formats a message used only as an accessible name: an `aria-label`, or a
 * label the shell hides visually. People say these names to voice control
 * and find them with a screen reader, and tests find controls by them, so
 * isolates would put characters in them that nobody can type or say.
 * Instead each string argument loses its embeddings, overrides and
 * isolates, so it still cannot reorder the name around it where assistive
 * technology draws it (a caption panel, a braille display) (§9). Text that
 * is drawn, a `title` tooltip included, uses `t` and keeps its isolates.
 */
export function formatAccessibleName(intl: IntlShape, id: MessageId, values?: MessageValues): string {
  return String((intl.formatMessage as FormatMessage)({id}, withoutBidiControls(values)));
}

function withoutBidiControls(values: MessageValues | undefined): MessageValues | undefined {
  if (!values) return values;
  let result: MessageValues | undefined;
  for (const [name, value] of Object.entries(values)) {
    if (typeof value !== 'string' || !BIDI_CONTROLS.test(value)) continue;
    BIDI_CONTROLS.lastIndex = 0;
    result ??= {...values};
    result[name] = value.replace(BIDI_CONTROLS, '');
  }
  return result ?? values;
}

/** Formats a message with React values or tag placeholders the shell maps to its own components (§9). */
export function formatRich(intl: IntlShape, id: MessageId, values: RichValues): React.ReactNode {
  const result = (intl.formatMessage as FormatMessage)({id}, isolated(intl, id, values));
  return Array.isArray(result) ? React.createElement(React.Fragment, null, ...result) : result;
}

/** `t` formats plain text; `rich` takes React values, such as a quoted label in `<bdi>`; `accessibleName` formats a name that is never drawn. */
export function useT() {
  const {intl} = useLanguage();
  return useMemo(() => {
    const t = (id: MessageId, values?: MessageValues) => formatText(intl, id, values);
    const rich = (id: MessageId, values: RichValues) => formatRich(intl, id, values);
    const accessibleName = (id: MessageId, values?: MessageValues) => formatAccessibleName(intl, id, values);
    return Object.assign(t, {rich, accessibleName, intl});
  }, [intl]);
}

/** Wraps a label or value quoted inside a message, so right-to-left text cannot reorder the sentence (§9). */
export function quote(value: React.ReactNode): React.ReactNode {
  return <bdi>{value}</bdi>;
}
