// The notices some minutes before the member's own records (ADR 0054 §5):
// the native shell keeps the member's setting at `/api/device/reminders`,
// says what the open workspace declares, and tells the page when the
// member tapped a notice. The phone writes each notice itself, from a text
// and a time. In a browser the shell is absent and nothing is offered.

export const remindersPath = '/api/device/reminders';
export const remindersOpenedPath = '/api/device/reminders/opened';

/** One thing the open workspace lets the phone remind the member of. */
export type ReminderOffer = {
  /** The declaration's id, as the shell names it. */
  id: string;
  /** What the member's switch says, in the page's language. Plugin text. */
  setting: string;
  /** The whole notice, in the page's language and with the lead time. Plugin text. */
  text: string;
  enabled: boolean;
};

/** Whether the member lets the app notify them, as the phone says it. */
export type ReminderSystem = 'ready' | 'not_asked' | 'off_in_system';

export type ReminderState = {
  /** Whether this device writes notices at all: only the iPhone app. */
  available: boolean;
  system: ReminderSystem | null;
  /** The language the notices are written in. */
  language: string | null;
  /** How long before a record's time the member is reminded, in minutes. */
  leadMinutes: number;
  /** The lead times to pick from. */
  leadOptions: number[];
  reminders: ReminderOffer[];
};

export type ReminderChange = {reminder?: string; enabled?: boolean; leadMinutes?: number; language?: string};

/** Why a change was not made: each has its own message. */
export type ReminderFailure = 'off_in_system' | 'unavailable' | 'failed';

export class ReminderError extends Error {
  constructor(readonly reason: ReminderFailure) {
    super(reason);
  }
}

export type ReminderClient = {
  /**
   * The setting and the phone's state, worded in `language`. A device
   * without it answers `available: false`; a read that failed rejects with
   * a `ReminderError`, so "not now" is never taken for "not here".
   */
  state(language?: string, signal?: AbortSignal): Promise<ReminderState>;
  /** Turns one declaration on or off, or changes the lead time or the language. */
  change(change: ReminderChange): Promise<ReminderState>;
  /** Waits a while for the member to tap a notice: the object whose list opens, or null. */
  nextOpened(signal?: AbortSignal): Promise<string | null>;
};

export const remindersUnavailable: ReminderState = {available: false, system: null, language: null, leadMinutes: 30, leadOptions: [], reminders: []};

/** Told on the window when the setting changes, so the watcher reads it again. */
export const remindersChangedEvent = 'limiara:reminders-changed';

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

const text = (value: unknown): string => typeof value === 'string' ? value : '';
const isMinutes = (value: unknown): value is number => typeof value === 'number' && Number.isInteger(value) && value > 0;

function stateFrom(value: unknown): ReminderState {
  const body = record(value);
  const available = body.available === true;
  return {
    available,
    system: available && (body.system === 'ready' || body.system === 'not_asked' || body.system === 'off_in_system') ? body.system : null,
    language: typeof body.language === 'string' ? body.language : null,
    leadMinutes: isMinutes(body.lead_minutes) ? body.lead_minutes : remindersUnavailable.leadMinutes,
    leadOptions: Array.isArray(body.lead_options) ? body.lead_options.filter(isMinutes) : [],
    reminders: (Array.isArray(body.reminders) ? body.reminders : []).flatMap(item => {
      const entry = record(item);
      if (!text(entry.id) || !text(entry.text)) return [];
      return [{id: text(entry.id), setting: text(entry.setting) || text(entry.text), text: text(entry.text), enabled: entry.enabled === true}];
    }),
  };
}

const failures: Record<string, ReminderFailure> = {
  'reminders.off_in_system': 'off_in_system',
  'reminders.unavailable': 'unavailable',
};

export function createReminderClient(fetcher: typeof fetch = fetch): ReminderClient {
  return {
    async state(language, signal) {
      const path = language ? `${remindersPath}?language=${encodeURIComponent(language)}` : remindersPath;
      let response: Response;
      try {
        response = await fetcher(path, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
      } catch {
        throw new ReminderError('failed');
      }
      // A shell without these routes writes no notices.
      if (response.status === 404) return remindersUnavailable;
      if (!response.ok) throw new ReminderError('failed');
      let body: unknown;
      try {
        body = await response.json();
      } catch {
        throw new ReminderError('failed');
      }
      return stateFrom(body);
    },
    async change(change) {
      let response: Response;
      try {
        response = await fetcher(remindersPath, {method: 'PUT', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({reminder: change.reminder, enabled: change.enabled, lead_minutes: change.leadMinutes, language: change.language})});
      } catch {
        throw new ReminderError('failed');
      }
      const body = record(await response.json().catch(() => ({})));
      if (!response.ok) throw new ReminderError(failures[text(body.code)] ?? 'failed');
      return stateFrom(body);
    },
    async nextOpened(signal) {
      const response = await fetcher(remindersOpenedPath, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
      if (response.status === 204) return null;
      if (!response.ok) throw new ReminderError(response.status === 503 ? 'unavailable' : 'failed');
      return text(record(await response.json().catch(() => ({}))).object) || null;
    },
  };
}
