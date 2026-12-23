// The arrival prompt on the phone (ADR 0041 §13): the native shell keeps
// the member's setting at `/api/device/arrival` and answers the questions
// the phone raises at `/api/device/arrival/prompt`. The page never learns
// where the phone is: a question arrives with the records due at the
// place, read as the member, and saying yes runs their ordinary quick
// action. In a browser the shell is absent and nothing is offered.

export const arrivalPath = '/api/device/arrival';
export const arrivalPromptPath = '/api/device/arrival/prompt';

/** What the phone lets the app do with its position. */
export type ArrivalLocation = 'not_determined' | 'denied' | 'when_in_use' | 'always';

export type ArrivalState = {
  /** Whether this device asks on arriving at all: only the iPhone app. */
  available: boolean;
  /** Whether the open workspace has something to ask about. */
  offered: boolean;
  enabled: boolean;
  radiusM: number;
  radiusMinM: number;
  radiusMaxM: number;
  /** The language the lock screen's question is written in. */
  language: string | null;
  location: ArrivalLocation | null;
  /** Whether the phone may show the question with the app closed. */
  notifications: boolean | null;
  /** How many places the phone watches now. */
  watched: number;
};

/** A record due at the place, and the action that starts it. */
export type ArrivalRecord = {object: string; id: string; name: string; action: string; version: number};

/** A question for the member; its words are the plugin's, in the member's language. */
export type ArrivalPrompt = {
  /** The member already said yes on the lock screen. */
  accepted: boolean;
  question: string;
  accept: string;
  decline: string;
  records: ArrivalRecord[];
};

export type ArrivalChange = {enabled?: boolean; radiusM?: number; language?: string};

/** Why a change was not made: each has its own message. */
export type ArrivalFailure = 'denied' | 'unavailable' | 'failed';

export class ArrivalError extends Error {
  constructor(readonly reason: ArrivalFailure) {
    super(reason);
  }
}

export type ArrivalClient = {
  /** The setting and the phone's state. Asks the member nothing. */
  state(signal?: AbortSignal): Promise<ArrivalState>;
  /** Changes the setting. Turning it on makes the phone ask for the position. */
  change(change: ArrivalChange): Promise<ArrivalState>;
  /** Waits a while for the next question; null when none came. */
  nextPrompt(signal?: AbortSignal): Promise<ArrivalPrompt | null>;
};

export const arrivalUnavailable: ArrivalState = {available: false, offered: false, enabled: false, radiusM: 150, radiusMinM: 50, radiusMaxM: 500, language: null, location: null, notifications: null, watched: 0};

/** Told on the window when a yes to the prompt changed a record, so what shows it reads it again. */
export const arrivalStartedEvent = 'limiara:arrival-started';

/** Told on the window when the setting changes, so the watcher reads it again. */
export const arrivalChangedEvent = 'limiara:arrival-changed';

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

const text = (value: unknown): string => typeof value === 'string' ? value : '';
const count = (value: unknown, fallback: number): number => typeof value === 'number' && Number.isFinite(value) ? value : fallback;
const locations: readonly string[] = ['not_determined', 'denied', 'when_in_use', 'always'];

function stateFrom(value: unknown): ArrivalState {
  const body = record(value);
  if (body.available !== true) return arrivalUnavailable;
  return {
    available: true,
    offered: body.offered === true,
    enabled: body.enabled === true,
    radiusM: count(body.radius_m, 150),
    radiusMinM: count(body.radius_min_m, 50),
    radiusMaxM: count(body.radius_max_m, 500),
    language: typeof body.language === 'string' ? body.language : null,
    location: typeof body.location === 'string' && locations.includes(body.location) ? body.location as ArrivalLocation : null,
    notifications: typeof body.notifications === 'boolean' ? body.notifications : null,
    watched: count(body.watched, 0),
  };
}

function promptFrom(value: unknown): ArrivalPrompt | null {
  const body = record(value);
  const records = (Array.isArray(body.records) ? body.records : []).flatMap(item => {
    const entry = record(item);
    const version = entry.version;
    if (!text(entry.object) || !text(entry.id) || !text(entry.action) || typeof version !== 'number') return [];
    return [{object: text(entry.object), id: text(entry.id), name: text(entry.name), action: text(entry.action), version}];
  });
  return {accepted: body.accepted === true, question: text(body.question_here), accept: text(body.accept), decline: text(body.decline), records};
}

const failures: Record<string, ArrivalFailure> = {
  'arrival.location_denied': 'denied',
  'arrival.unavailable': 'unavailable',
};

export function createArrivalClient(fetcher: typeof fetch = fetch): ArrivalClient {
  return {
    async state(signal) {
      try {
        const response = await fetcher(arrivalPath, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
        if (!response.ok) return arrivalUnavailable;
        return stateFrom(await response.json().catch(() => ({})));
      } catch {
        return arrivalUnavailable;
      }
    },
    async change(change) {
      let response: Response;
      try {
        response = await fetcher(arrivalPath, {method: 'PUT', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({enabled: change.enabled, radius_m: change.radiusM, language: change.language})});
      } catch {
        throw new ArrivalError('failed');
      }
      const body = record(await response.json().catch(() => ({})));
      if (!response.ok) throw new ArrivalError(failures[text(body.code)] ?? 'failed');
      return stateFrom(body);
    },
    async nextPrompt(signal) {
      const response = await fetcher(arrivalPromptPath, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
      if (response.status === 204) return null;
      if (!response.ok) throw new ArrivalError(response.status === 503 ? 'unavailable' : 'failed');
      return promptFrom(await response.json().catch(() => ({})));
    },
  };
}
