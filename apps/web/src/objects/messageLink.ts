// Opening the phone's own Messages app with a text already written (ADR
// 0041 §9). Limiara sends nothing: the member reads, changes and sends the
// text themselves.
//
// Messages is opened by the iPhone app's shell, which is handed the number
// and the text and builds the `sms:` link itself, allowing no other
// scheme. The web builds no link at all: it passes on two validated parts,
// a number that is a leading `+` and 7 to 15 digits and a text of at most
// 300 characters, so nothing in a name or a field can add a recipient, a
// parameter or another scheme.

import {inDeviceShell} from '../device/session';
import {isMessageBody, isMessageNumber} from './api';

export {isMessageBody, isMessageNumber, MESSAGE_BODY_MAX, preparedMessageFromApi, type PreparedMessage} from './api';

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
    if (!isMessageNumber(to) || !isMessageBody(body)) return false;
    try {
      const response = await fetcher(messagePath, {method: 'POST', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({to, body})});
      return response.ok && (await answerOf(response)).opened === true;
    } catch {
      return false;
    }
  },
};
