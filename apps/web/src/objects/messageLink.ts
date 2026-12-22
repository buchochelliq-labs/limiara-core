// The link that opens the phone's own Messages app with a text already
// written (ADR 0041 §9). Limiara sends nothing: the member reads, changes
// and sends the text themselves.
//
// Messages is opened by the iPhone app's shell, which is handed the number
// and the text and builds the `sms:` link itself, allowing no other scheme.
// The link built here is only the member's way back to Messages, shown on
// the card. Both are built from two validated parts only: a number that is
// a leading `+` and 7 to 15 digits, and a body that is percent-encoded in
// full. No record text reaches a link any other way, so nothing in a name
// or a field can add a recipient, a parameter or another scheme.

import {inDeviceShell} from '../device/session';

/** The longest body a link carries; the engine cuts a message to 300 characters. */
export const MESSAGE_BODY_MAX = 300;

/** Characters `encodeURIComponent` leaves as they are, encoded too. */
const encodeStrictly = (text: string) => encodeURIComponent(text).replace(/[!'()*]/g, character => `%${character.charCodeAt(0).toString(16).toUpperCase()}`);

/** A number as the engine writes one: an optional `+` and 7 to 15 digits. */
export const isMessageNumber = (to: string) => /^\+?\d{7,15}$/.test(to);

/**
 * An `sms:` link to `to` with `body` prefilled, in the form iOS documents
 * (`sms:<number>&body=<text>`); null when `to` is not a number or there is
 * no text, so Messages is never opened blank.
 */
export function smsHref(to: string, body: string): string | null {
  if (!isMessageNumber(to) || body.trim() === '') return null;
  // Whole characters, so the cut never splits a surrogate pair.
  const text = Array.from(body).slice(0, MESSAGE_BODY_MAX).join('');
  try {
    return `sms:${to}&body=${encodeStrictly(text)}`;
  } catch {
    // A lone surrogate cannot be encoded.
    return null;
  }
}

/** The shell route that opens Messages; only the iPhone app has it. */
export const messagePath = '/api/device/message';

const answerOf = async (response: Response): Promise<Record<string, unknown>> => {
  const answer: unknown = await response.json().catch(() => ({}));
  return answer !== null && typeof answer === 'object' && !Array.isArray(answer) ? answer as Record<string, unknown> : {};
};

/** What a prepared message needs of where the app runs; tests replace it. */
export const messageHost = {
  /**
   * Whether this is the iPhone app, where a message is opened. The shell
   * says so itself: a browser, and the Android and desktop shells, have no
   * such command, and an action there only saves.
   */
  async onPhone(fetcher: typeof fetch = fetch): Promise<boolean> {
    if (!inDeviceShell()) return false;
    try {
      const response = await fetcher(messagePath, {headers: {Accept: 'application/json'}});
      return response.ok && (await answerOf(response)).available === true;
    } catch {
      return false;
    }
  },
  /**
   * Asks the shell to open Messages to `to` with `body` written. The shell
   * is given the number and the text, never a link: it builds and checks
   * the `sms:` link itself. True only when the phone took it.
   */
  async open(to: string, body: string, fetcher: typeof fetch = fetch): Promise<boolean> {
    if (!isMessageNumber(to) || body.trim() === '') return false;
    try {
      const response = await fetcher(messagePath, {method: 'POST', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({to, body})});
      return response.ok && (await answerOf(response)).opened === true;
    } catch {
      return false;
    }
  },
};
