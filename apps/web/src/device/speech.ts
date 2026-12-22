// Speech on the phone (ADR 0051 §2): the native shell recognises what the
// member says at `/api/device/speech`, on the device only, and answers the
// text. Nothing is saved by speaking: the text fills what the member then
// checks, edits and saves as usual. The transcript is untrusted data and
// is shown as text. In a browser the shell is absent, `available` is
// false and no microphone is offered: the browser's own speech service
// would send the audio away.

export const speechPath = '/api/device/speech';
export const speechStopPath = '/api/device/speech/stop';

/** Why a listen gave no text: each has its own message. */
export type SpeechFailure = 'denied' | 'unavailable' | 'busy' | 'failed';

export class SpeechError extends Error {
  constructor(readonly reason: SpeechFailure) {
    super(reason);
  }
}

export type SpeechClient = {
  /** Whether the language can be recognised on this device; false wherever the shell cannot. Asks the member nothing. */
  available(language: string, signal?: AbortSignal): Promise<boolean>;
  /** Listens once: the text heard, or null when nothing was. The first time, the phone asks for the microphone. */
  listen(language: string): Promise<string | null>;
  /** The member's Done: the listen under way ends and answers what it heard. */
  stop(): Promise<void>;
};

/**
 * The tag the phone's recogniser is asked for, from the member's language
 * in Limiara (ADR 0042): Portuguese is European Portuguese, as the
 * catalogue is; any other tag is passed as it is.
 */
export function speechLanguage(language: string): string {
  return language === 'pt' ? 'pt-PT' : language;
}

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

const failures: Record<string, SpeechFailure> = {
  'speech.denied': 'denied',
  'speech.unavailable': 'unavailable',
  'speech.busy': 'busy',
};

export function createSpeechClient(fetcher: typeof fetch = fetch): SpeechClient {
  return {
    async available(language, signal) {
      try {
        const response = await fetcher(`${speechPath}?${new URLSearchParams({language: speechLanguage(language)})}`, {signal, headers: {Accept: 'application/json'}});
        if (!response.ok) return false;
        return record(await response.json().catch(() => ({}))).available === true;
      } catch {
        return false;
      }
    },
    async listen(language) {
      let response: Response;
      try {
        response = await fetcher(speechPath, {method: 'POST', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({language: speechLanguage(language)})});
      } catch {
        throw new SpeechError('failed');
      }
      const body = record(await response.json().catch(() => ({})));
      if (!response.ok) {
        const code = typeof body.code === 'string' ? body.code : '';
        throw new SpeechError(failures[code] ?? 'failed');
      }
      const transcript = body.transcript;
      return typeof transcript === 'string' && transcript.trim() ? transcript : null;
    },
    async stop() {
      try {
        await fetcher(speechStopPath, {method: 'POST'});
      } catch {
        // The listen ends on its own after silence or a minute.
      }
    },
  };
}
