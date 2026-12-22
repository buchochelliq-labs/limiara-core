// The link that opens the phone's own Messages app with a text already
// written (ADR 0041 §9). Limiara sends nothing: the member reads, changes
// and sends the text themselves.
//
// The link is built here, from two validated parts only: a number that is a
// leading `+` and digits, and a body that is percent-encoded in full. No
// record text reaches the link any other way, so nothing in a name or a
// field can add a recipient, a parameter or another scheme.

import {inDeviceShell} from '../device/session';

/** The longest body a link carries; the engine cuts a message to 300 characters. */
export const MESSAGE_BODY_MAX = 300;

/** Characters `encodeURIComponent` leaves as they are, encoded too. */
const encodeStrictly = (text: string) => encodeURIComponent(text).replace(/[!'()*]/g, character => `%${character.charCodeAt(0).toString(16).toUpperCase()}`);

/**
 * An `sms:` link to `to` with `body` prefilled, in the form iOS documents
 * (`sms:<number>&body=<text>`); null when `to` is not a number.
 */
export function smsHref(to: string, body: string): string | null {
  if (!/^\+?\d{3,20}$/.test(to)) return null;
  // Whole characters, so the cut never splits a surrogate pair.
  const text = Array.from(body).slice(0, MESSAGE_BODY_MAX).join('');
  let encoded: string;
  try {
    encoded = encodeStrictly(text);
  } catch {
    // A lone surrogate cannot be encoded: open Messages without a text.
    encoded = '';
  }
  return encoded ? `sms:${to}&body=${encoded}` : `sms:${to}`;
}

/** What a prepared message needs of where the app runs; tests replace it. */
export const messageHost = {
  /** Whether this is the phone's app, where a message is opened; on the web an action only saves. */
  onPhone: (): boolean => inDeviceShell(),
  /** Hands the link to the phone, which opens Messages. Only `sms:` links built by {@link smsHref} are passed. */
  open: (href: string): void => {
    if (href.startsWith('sms:')) window.location.assign(href);
  },
};
