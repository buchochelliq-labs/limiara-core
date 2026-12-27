import type {CardJourney} from './api';

/**
 * What this phone knows of the way to a record: when the member left and
 * about when they arrive (ADR 0041 §10). In memory only, for as long as the
 * member stays in the workspace: never on the record, and never sent.
 */
export type Way = {
  /** Where to, as it was: another address makes the arrival wrong. */
  to: string;
  leftAt?: number;
  arrivesAt?: number;
};
export type Ways = Map<string, Way>;

const sessions = new Map<string, Ways>();

export function waysOf(workspaceId: string, memberId: string): Ways {
  const key = JSON.stringify([workspaceId, memberId]);
  const known = sessions.get(key) ?? new Map<string, Way>();
  sessions.set(key, known);
  return known;
}

/** At a switch of workspace and at sign-out. */
export function forgetWays(): void {
  sessions.clear();
}

const addressOf = (journey: CardJourney) => JSON.stringify(journey.to ?? null);

/** What is known of the way to `record`, when it still leads to the same address. */
export function wayTo(ways: Ways, record: string, journey: CardJourney): Way | undefined {
  const way = ways.get(record);
  return way?.to === addressOf(journey) ? way : undefined;
}

/** The member just left for `record`: whatever was known of an earlier way is over. */
export function setOff(ways: Ways, record: string, journey: CardJourney, leftAt: number): void {
  ways.set(record, {to: addressOf(journey), leftAt});
}

/**
 * About when the member arrives, worked out from one route. Every arrival
 * time passes here, and only here: what shows it outside the app, such as
 * the phone's lock screen, is handed it from this call.
 */
export function arrives(ways: Ways, record: string, journey: CardJourney, arrivesAt: number): void {
  ways.set(record, {...(wayTo(ways, record, journey) ?? {to: addressOf(journey)}), arrivesAt});
}
