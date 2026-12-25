import {restoreAll, type BinRow, type RestoreFailure, type RestoreResult, type RestoreStep} from './bin';
import {deleteAll, emptyAll, REMOVE_AT_ONCE, type BinToEmpty, type DeletionResult, type EmptyingResult, type Kept, type Removal, type RemovalClient} from './binRemoval';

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
export type RestoreReport = Asked & {kind: 'restore'; result: RestoreResult; outcome?: Outcome};

/** What a deletion did, once the bin was read again. */
export type Deleted = {
  /** What stays, and why. */
  kept: Kept[];
  /** How many were not in the bin any more. */
  gone: number;
  /** The same, after nobody had answered about them: they most likely went with that request. */
  perhaps: number;
  /** Nobody answered about these, and they are still in the bin. */
  there: number;
  /** Nor can anyone say whether these are. */
  unknown: number;
};
export type DeleteReport = {kind: 'delete'; asked: Removal; result: DeletionResult; outcome?: Deleted};
/** What an emptying did, and what the bin holds now; null where nobody said. `listed`: the list still has records. */
export type EmptyReport = {kind: 'empty'; result: EmptyingResult; outcome?: {now: BinToEmpty | null; listed: boolean}};
export type Report = RestoreReport | DeleteReport | EmptyReport;

/** Work in the bin that goes on: the record a restore is at, or how many have gone, of how many. */
export type Run = {
  readonly kind: Report['kind'];
  at: number;
  readonly total: number;
  /** Whether a request may still be stopped before it is sent. */
  readonly stoppable: boolean;
  /** Asked to stop: it does before the next request. */
  stopping: boolean;
  stop(): void;
  listen(changed: () => void): () => void;
  readonly done: Promise<Report>;
};

/**
 * What the member does in a workspace beyond one page (ADR 0056 §4): a
 * restore, a deletion for good or an emptying goes on while they open other
 * pages, one at a time, and stops when they switch workspace or sign out. What it did waits here to be told.
 */
export type Stay = {
  run: Run | null;
  last: Report | null;
  /** Records nobody answered about: one that is gone at the next try may have been restored by the last. */
  readonly doubtful: Set<string>;
  /** The same for deletions: one that is gone at the next try most likely went with the last. */
  readonly unsure: Set<string>;
  begin(client: Parameters<typeof restoreAll>[0], steps: readonly RestoreStep[], asked: Asked): Run;
  /** Deletes for good what the member said yes to. */
  remove(client: Pick<RemovalClient, 'deleteFromBin'>, asked: Removal): Run;
  /** Empties the bin, which the member said yes to. */
  empty(client: Pick<RemovalClient, 'emptyBin'>, asked: BinToEmpty): Run;
  /** The member leaves the workspace, or signs out. */
  end(): void;
};

/**
 * `same` tells whether the member is still the one signed in, asked before
 * each request; null when nobody could say. A restore then goes on, and finds
 * out itself; what cannot be undone does not.
 */
export function createStay(same?: () => Promise<boolean | null>): Stay {
  let staying = new AbortController();
  type Controls = {same?: () => Promise<boolean | null>; stopped: () => boolean; at: (at: number) => void};
  function start(kind: Run['kind'], from: number, total: number, stoppable: boolean, work: (controls: Controls) => Promise<Report>): Run {
    const {signal} = staying;
    const listeners = new Set<() => void>();
    const changed = () => listeners.forEach(listener => listener());
    const done = Promise.resolve().then(() => work({
      same,
      stopped: () => run.stopping || signal.aborted,
      at: at => { run.at = at; changed(); },
    })).then(report => {
      stay.run = null;
      stay.last = report;
      return report;
    });
    const run: Run = {
      kind, at: from, total, stoppable, stopping: false, done,
      stop() { run.stopping = true; changed(); },
      listen(listener) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    };
    stay.run = run;
    return run;
  }
  const stay: Stay = {
    run: null,
    last: null,
    doubtful: new Set(),
    unsure: new Set(),
    begin: (client, steps, asked) => start('restore', 1, steps.length, true, async controls => ({kind: 'restore', ...asked, result: await restoreAll(client, steps, {...controls, same: same && (async () => await same() !== false)})})),
    remove: (client, asked) => start('delete', 0, asked.going.length + asked.linked, asked.going.length > REMOVE_AT_ONCE, async controls => ({kind: 'delete', asked, result: await deleteAll(client, asked.going, controls)})),
    empty: (client, asked) => start('empty', 0, asked.count, asked.count > REMOVE_AT_ONCE, async controls => ({kind: 'empty', result: await emptyAll(client, asked, controls)})),
    // A sign-out can fail and leave the member here, so what starts later is not stopped with it.
    end() { staying.abort(); staying = new AbortController(); },
  };
  return stay;
}
