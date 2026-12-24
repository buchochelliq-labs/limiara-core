/**
 * The actions sent without an answer that settles them, by record and
 * action, with the version each was sent at. One may have been saved, so it
 * is sent again at that version, which the engine refuses as a conflict if
 * it was, whatever the card has read since. In memory only, for as long as
 * the member stays in the workspace: it outlives the card.
 */
export type Unanswered = Map<string, number>;

const sessions = new Map<string, Unanswered>();

export function unansweredOf(workspaceId: string, memberId: string): Unanswered {
  const key = JSON.stringify([workspaceId, memberId]);
  const known = sessions.get(key) ?? new Map<string, number>();
  sessions.set(key, known);
  return known;
}

/** At a switch of workspace and at sign-out. */
export function forgetUnanswered(): void {
  sessions.clear();
}
