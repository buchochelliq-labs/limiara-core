declare module 'virtual:limiara-locales' {
  import type {MessageFormatElement} from '@formatjs/icu-messageformat-parser';
  export type CompiledMessages = Record<string, MessageFormatElement[]>;
  /** The source language's messages, always bundled: every other language falls back to them. */
  export const sourceMessages: CompiledMessages;
  export const sourceLanguage: string;
  /** Every language this build can show, the source first; pseudo-locales are listed apart. */
  export const languages: readonly string[];
  /** `en-XA` and `ar-XB` in development and test builds; empty in release builds. */
  export const pseudoLocales: readonly string[];
  /** The languages Settings → Language lists, in order. */
  export const selectable: readonly string[];
  /** The selectable languages offered before their review (ADR 0042 §10), which Settings marks as previews. */
  export const preview: readonly string[];
  /** The first day of the week of each language that states one, as `Intl` counts it: 1 is Monday, 7 Sunday. */
  export const firstDays: Readonly<Record<string, number>>;
  /** A fixed map from each language to the import of its chunk. */
  export const loaders: Readonly<Record<string, () => Promise<{default: CompiledMessages}>>>;
}
