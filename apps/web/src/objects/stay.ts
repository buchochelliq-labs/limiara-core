import {restoreAll, type BinRow, type RestoreFailure, type RestoreResult, type RestoreStep} from './bin';

/**
 * A record that was not restored. Where nobody answered, `doubt` says what
 * the bin tells: the record is `there` still, though the server may yet
 * finish, or it is `unknown` whether it is.
 */
export type Failure = RestoreFailure & {doubt?: 'there' | 'unknown'};
/** What a run did, once the bin was read again: `gone` had no answer, and are no longer in the bin. */
export type Outcome = Omit<RestoreResult, 'failures'> & {failures: Failure[]; gone: RestoreStep[]};

/** What the page needs to tell what a run did, also after it was left. */
export type Asked = {
  picked: readonly BinRow[];
  several: boolean;
  /** The names as the bin has them, to look a record up by. */
  names: ReadonlyMap<string, string>;
  /** The records whose feature was off. */
  featureOff: ReadonlySet<string>;
};
/** `outcome` is there once the member was told. */
export type Report = Asked & {result: RestoreResult; outcome?: Outcome};

/** A restore that goes on: the record it is at, of how many. */
export type Run = {
  at: number;
  readonly total: number;
  /** Asked to stop: it does before the next record. */
  stopping: boolean;
  stop(): void;
  listen(changed: () => void): () => void;
  readonly done: Promise<Report>;
};

/**
 * What the member does in a workspace beyond one page (ADR 0056 §4): a
 * restore goes on while they open other pages, one at a time, and stops when
 * they switch workspace or sign out. What it did waits here to be told.
 */
export type Stay = {
  run: Run | null;
  last: Report | null;
  /** Records nobody answered about: one that is gone at the next try may have been restored by the last. */
  readonly doubtful: Set<string>;
  begin(client: Parameters<typeof restoreAll>[0], steps: readonly RestoreStep[], asked: Asked): Run;
  /** The member leaves the workspace, or signs out. */
  end(): void;
};

/** `same` tells whether the member is still the one signed in, asked before each record. */
export function createStay(same?: () => Promise<boolean>): Stay {
  let staying = new AbortController();
  const stay: Stay = {
    run: null,
    last: null,
    doubtful: new Set(),
    begin(client, steps, asked) {
      const {signal} = staying;
      const listeners = new Set<() => void>();
      const changed = () => listeners.forEach(listener => listener());
      const done = Promise.resolve().then(() => restoreAll(client, steps, {
        same,
        stopped: () => run.stopping || signal.aborted,
        at: at => { run.at = at; changed(); },
      })).then(result => {
        const report: Report = {...asked, result};
        stay.run = null;
        stay.last = report;
        return report;
      });
      const run: Run = {
        at: 1, total: steps.length, stopping: false, done,
        stop() { run.stopping = true; changed(); },
        listen(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
      };
      stay.run = run;
      return run;
    },
    // A sign-out can fail and leave the member here, so what starts later is not stopped with it.
    end() { staying.abort(); staying = new AbortController(); },
  };
  return stay;
}
