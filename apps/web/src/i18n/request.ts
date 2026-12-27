/**
 * The language requests ask labels in (ADR 0042 §1, §4). The server and
 * the device's own engine give the names of objects, fields and options in
 * the language of `Accept-Language`, so every client sends the language
 * the shell shows, not the browser's: a member may have chosen another.
 */
let activeLanguage = 'en';

/** Kept current by the provider, as the format locale is. */
export function setRequestLanguage(language: string): void {
  activeLanguage = language;
}

export function requestLanguage(): string {
  return activeLanguage;
}

/** `fetch`, asking for the shell's language unless the request says another. */
export const languageFetch: typeof fetch = (input, init) => {
  const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
  if (!headers.has('accept-language')) headers.set('accept-language', activeLanguage);
  return fetch(input, {...init, headers});
};
