import {HOLD_AFTER_MS, HOLD_MS, HOLD_RETRY_MS, refusalOf} from './revalidation';

/** How often the features are read again while nothing else asks for it. */
export const REREAD_EVERY_MS = 15_000;

export type FeatureReadsHost<T> = {
  /** Reads a workspace's features. It always ends, in an answer or a failure, or when `signal` ends it. */
  read(workspace: string, signal: AbortSignal): Promise<T>;
  /** Whether the app is in front. */
  inFront(): boolean;
  /** The features are in: `first` for a workspace that was opened, else for its pages again. */
  answered(features: T, first: boolean): void;
  /** The pages go, or never came: the features were refused, or could not be read for too long. */
  gone(reason: unknown, first: boolean): void;
  /** Whether the phone's files are locked, so that the pages stay but must not be seen. */
  locked(locked: boolean): void;
};

/**
 * Reads the features of the open workspace, and says when its pages show
 * and when they go. Every timer of it lives here, in one of four phases:
 *
 * - `idle`: no workspace.
 * - `opening`: its first read is out. Nothing but another `open` or `stop`
 *   ends that read, so it always comes to `open` or `gone`.
 * - `open`: the pages show. A read that fails for now is tried again, and
 *   the pages stay until `trouble` runs out.
 * - `gone`: they do not. It goes on reading, and a good answer opens them.
 */
export class FeatureReads<T> {
  private phase: 'idle' | 'opening' | 'open' | 'gone' = 'idle';
  private workspace = '';
  private out: AbortController | undefined;
  private every: ReturnType<typeof setInterval> | undefined;
  /**
   * While the pages show and no good answer has come since a read went out:
   * how long that took with the app in front (`spent`, and since `since`
   * when it is there now), and at how much of it the pages go (`end`). It
   * outlives the reads, so one that starts over buys no time.
   */
  private trouble: {spent: number; since?: number; end: number; tried: number; deadline?: ReturnType<typeof setTimeout>; retry?: ReturnType<typeof setTimeout>} | undefined;

  constructor(private readonly host: FeatureReadsHost<T>) {}

  /** Opens a workspace, in place of whatever was open or opening. */
  open(workspace: string): void {
    this.stop();
    this.workspace = workspace;
    this.phase = 'opening';
    this.every = setInterval(() => this.again(), REREAD_EVERY_MS);
    this.send();
  }

  /** Ends every read and every timer. */
  stop(): void {
    this.out?.abort();
    this.out = undefined;
    this.settle();
    clearInterval(this.every);
    this.phase = 'idle';
  }

  /** Reads the features again, unless a read is out. */
  again(): void {
    if (this.phase !== 'idle' && !this.out) this.send();
  }

  /** Reads the features now, in place of a read that is out: what they are asked in changed, such as the language. */
  renew(): void {
    if (this.phase === 'idle') return;
    this.out?.abort();
    this.send();
  }

  /** The app came to the front, or left it. */
  moved(): void {
    this.count();
    if (!this.host.inFront() || this.phase === 'idle' || this.phase === 'opening') return;
    // A read again that was out when the app left may never be answered.
    this.out?.abort();
    this.send();
  }

  private send(): void {
    const reading = new AbortController();
    this.out = reading;
    if (this.phase === 'open' && !this.trouble) {
      this.trouble = {spent: 0, end: HOLD_AFTER_MS + HOLD_MS, tried: 0};
      this.count();
    }
    const ended = (then: () => void) => {
      if (this.out !== reading) return;
      this.out = undefined;
      then();
    };
    this.host.read(this.workspace, reading.signal).then(
      features => ended(() => this.good(features)),
      (reason: unknown) => ended(() => this.failed(reason)),
    );
  }

  private good(features: T): void {
    const first = this.phase === 'opening';
    this.settle();
    this.phase = 'open';
    this.host.answered(features, first);
  }

  private failed(reason: unknown): void {
    const refusal = refusalOf(reason);
    const trouble = this.trouble;
    if (!trouble || refusal === 'final') { this.leave(reason); return; }
    // From the first failure on the pages have their time, and no more for a later one.
    trouble.end = Math.min(trouble.end, this.spent() + HOLD_MS);
    // Only a good answer says that the files are open again.
    if (refusal === 'locked') this.host.locked(true);
    this.count();
    if (!this.host.inFront()) return;
    clearTimeout(trouble.retry);
    trouble.retry = setTimeout(() => this.again(), HOLD_RETRY_MS[trouble.tried] ?? HOLD_RETRY_MS[HOLD_RETRY_MS.length - 1]);
    trouble.tried += 1;
  }

  /** The pages go. A read that is still out goes on, and may bring them back. */
  private leave(reason: unknown): void {
    const first = this.phase === 'opening';
    this.settle();
    this.phase = 'gone';
    this.host.gone(reason, first);
  }

  private settle(): void {
    clearTimeout(this.trouble?.deadline);
    clearTimeout(this.trouble?.retry);
    this.trouble = undefined;
    this.host.locked(false);
  }

  private spent(): number {
    const {spent = 0, since} = this.trouble ?? {};
    return since === undefined ? spent : spent + Date.now() - since;
  }

  /** Counts the time of `trouble` while the app is in front only: away from it, the page's own code may stand still. */
  private count(): void {
    const trouble = this.trouble;
    if (!trouble) return;
    trouble.spent = this.spent();
    clearTimeout(trouble.deadline);
    if (this.host.inFront()) {
      trouble.since = Date.now();
      trouble.deadline = setTimeout(() => this.leave(undefined), Math.max(0, trouble.end - trouble.spent));
    } else {
      trouble.since = undefined;
      trouble.tried = 0;
      clearTimeout(trouble.retry);
    }
  }
}
