// What is in progress on the phone's lock screen (ADR 0054): the native
// shell keeps the member's setting at `/api/device/activity`, says what
// the open workspace declares, and tells the page when the member tapped
// the activity. The phone is handed a label and a start time; the page
// reads the same record through the ordinary API to show the same time.
// In a browser the shell is absent and nothing is offered.

export const activityPath = '/api/device/activity';
export const activityOpenedPath = '/api/device/activity/opened';

/** One thing the open workspace lets the phone show as in progress. */
export type ActivityOffer = {
  /** The declaration's id, as the shell names it. */
  id: string;
  /** What the member's switch says, in the page's language. Plugin text. */
  setting: string;
  /** What the lock screen shows, in the page's language. Plugin text. */
  label: string;
  enabled: boolean;
  /** The object, the field and its values that say a record is in progress. */
  object: string;
  whenField: string;
  whenValues: string[];
  /** The field that says since when. */
  sinceField: string;
  /** The state before it, of the same field and under the same switch, when there is one. */
  earlier?: ActivityStage;
};

/** One state a record is shown in: its label, the values that say so, and since when. */
export type ActivityStage = {label: string; whenValues: string[]; sinceField: string; /** Whether the lock screen also shows about when the member arrives, once known. */ arrival?: boolean};

/** Whether the phone's own settings let the app show an activity. */
export type ActivitySystem = 'ready' | 'off_in_system';

export type ActivityState = {
  /** Whether this device can show an activity at all: only the iPhone app. */
  available: boolean;
  system: ActivitySystem | null;
  /** The language the lock screen's label is written in. */
  language: string | null;
  activities: ActivityOffer[];
  /** Whether the phone is asked to show one now. */
  showing: boolean;
};

export type ActivityChange = {activity?: string; enabled?: boolean; language?: string};

/** Why a change was not made: each has its own message. */
export type ActivityFailure = 'off_in_system' | 'unavailable' | 'failed';

export class ActivityError extends Error {
  constructor(readonly reason: ActivityFailure) {
    super(reason);
  }
}

export type ActivityClient = {
  /**
   * The setting and the phone's state, worded in `language`. A device
   * without it answers `available: false`; a read that failed rejects with
   * an `ActivityError`, so "not now" is never taken for "not here".
   */
  state(language?: string, signal?: AbortSignal): Promise<ActivityState>;
  /** Turns one declaration on or off, or says which language the lock screen is in. */
  change(change: ActivityChange): Promise<ActivityState>;
  /** Waits a while for the member to tap the activity: the object whose list opens, or null. */
  nextOpened(signal?: AbortSignal): Promise<string | null>;
};

export const activityUnavailable: ActivityState = {available: false, system: null, language: null, activities: [], showing: false};

/** Told on the window when the setting changes, so the watcher reads it again. */
export const activityChangedEvent = 'limiara:activity-changed';

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

const text = (value: unknown): string => typeof value === 'string' ? value : '';

const texts = (value: unknown): string[] => Array.isArray(value) ? value.filter((one): one is string => typeof one === 'string') : [];

function earlierFrom(value: unknown): {earlier?: ActivityStage} {
  const entry = record(value);
  if (!text(entry.label) || !text(entry.since_field)) return {};
  return {earlier: {label: text(entry.label), whenValues: texts(entry.when_values), sinceField: text(entry.since_field), ...(entry.arrival === true ? {arrival: true} : {})}};
}

function stateFrom(value: unknown): ActivityState {
  const body = record(value);
  const activities = (Array.isArray(body.activities) ? body.activities : []).flatMap(item => {
    const entry = record(item);
    if (!text(entry.id) || !text(entry.label) || !text(entry.object) || !text(entry.when_field) || !text(entry.since_field)) return [];
    return [{id: text(entry.id), setting: text(entry.setting) || text(entry.label), label: text(entry.label), enabled: entry.enabled === true, object: text(entry.object), whenField: text(entry.when_field), whenValues: texts(entry.when_values), sinceField: text(entry.since_field), ...earlierFrom(entry.earlier)}];
  });
  const available = body.available === true;
  return {
    available,
    system: available && (body.system === 'ready' || body.system === 'off_in_system') ? body.system : null,
    language: typeof body.language === 'string' ? body.language : null,
    activities,
    showing: available && body.showing === true,
  };
}

const failures: Record<string, ActivityFailure> = {
  'activity.off_in_system': 'off_in_system',
  'activity.unavailable': 'unavailable',
};

export function createActivityClient(fetcher: typeof fetch = fetch): ActivityClient {
  return {
    async state(language, signal) {
      const path = language ? `${activityPath}?language=${encodeURIComponent(language)}` : activityPath;
      let response: Response;
      try {
        response = await fetcher(path, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
      } catch {
        throw new ActivityError('failed');
      }
      // A shell without these routes has no lock screen to show anything on.
      if (response.status === 404) return activityUnavailable;
      if (!response.ok) throw new ActivityError('failed');
      let body: unknown;
      try {
        body = await response.json();
      } catch {
        throw new ActivityError('failed');
      }
      return stateFrom(body);
    },
    async change(change) {
      let response: Response;
      try {
        response = await fetcher(activityPath, {method: 'PUT', headers: {Accept: 'application/json', 'Content-Type': 'application/json'}, body: JSON.stringify({activity: change.activity, enabled: change.enabled, language: change.language})});
      } catch {
        throw new ActivityError('failed');
      }
      const body = record(await response.json().catch(() => ({})));
      if (!response.ok) throw new ActivityError(failures[text(body.code)] ?? 'failed');
      return stateFrom(body);
    },
    async nextOpened(signal) {
      const response = await fetcher(activityOpenedPath, {signal, headers: {Accept: 'application/json'}, cache: 'no-store'});
      if (response.status === 204) return null;
      if (!response.ok) throw new ActivityError(response.status === 503 ? 'unavailable' : 'failed');
      return text(record(await response.json().catch(() => ({}))).object) || null;
    },
  };
}

/** What `offer` shows, in the order a record goes through it. */
export function activityStages(offer: ActivityOffer): ActivityStage[] {
  return offer.earlier ? [offer.earlier, offer] : [offer];
}

/** The state of `offer` that a record holding `values` is in, if any. */
export function activityStage(offer: ActivityOffer, values: Record<string, unknown>): ActivityStage | undefined {
  const state = values[offer.whenField];
  return typeof state === 'string' ? activityStages(offer).find(stage => stage.whenValues.includes(state)) : undefined;
}

/**
 * Since when `values` has been in its state under `offer`: the moment that
 * state's start field holds. A start in the future counts as now, as on
 * the lock screen. Undefined when the record is in none of the offer's
 * states or its start cannot be read.
 */
export function progressSince(offer: ActivityOffer, values: Record<string, unknown>, now: number): number | undefined {
  const stage = activityStage(offer, values);
  const since = stage && values[stage.sinceField];
  if (typeof since !== 'string' || !since) return undefined;
  const started = Date.parse(since);
  return Number.isFinite(started) ? Math.min(started, now) : undefined;
}

/** Elapsed time as the lock screen counts it: `m:ss`, then `h:mm:ss`. */
export function elapsedText(milliseconds: number): string {
  const seconds = Math.max(0, Math.floor(milliseconds / 1000));
  const two = (value: number) => String(value).padStart(2, '0');
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return hours > 0 ? `${hours}:${two(minutes)}:${two(seconds % 60)}` : `${minutes}:${two(seconds % 60)}`;
}
