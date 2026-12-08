/**
 * The member's language choice (ADR 0042 §2), kept per browser like other
 * per-browser settings. Storage can be unavailable (private windows,
 * blocked site data), so every access is guarded and the shell works
 * without it: the choice then lasts until the page closes.
 */
export const LANGUAGE_CHOICE_KEY = 'limiara.shell.language.v1';

export function readLanguageChoice(): string | null {
  try {
    const value = globalThis.localStorage?.getItem(LANGUAGE_CHOICE_KEY) ?? null;
    return value && value.length <= 64 ? value : null;
  } catch {
    return null;
  }
}

export function writeLanguageChoice(tag: string | null): void {
  try {
    if (tag) globalThis.localStorage?.setItem(LANGUAGE_CHOICE_KEY, tag);
    else globalThis.localStorage?.removeItem(LANGUAGE_CHOICE_KEY);
  } catch {
    // The choice still applies for this page; it is just not remembered.
  }
}
