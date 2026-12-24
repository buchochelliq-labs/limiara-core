/**
 * How long the member stays in a workspace, for work that outlives the page
 * it was started on (ADR 0056 §4): it goes on while they open other pages,
 * and stops when they switch workspace or sign out.
 */
export type Stay = {
  /** Aborted once the member leaves; work holds the one it started with. */
  signal(): AbortSignal;
  /** The member leaves the workspace, or signs out. */
  end(): void;
  /** What was last started, until it is done. */
  run: Promise<unknown> | null;
};

export function createStay(): Stay {
  let staying = new AbortController();
  return {
    signal: () => staying.signal,
    // A sign-out can fail and leave the member here, so what starts later is not stopped with it.
    end() { staying.abort(); staying = new AbortController(); },
    run: null,
  };
}
